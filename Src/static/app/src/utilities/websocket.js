/**
 * Secure WebSocket Manager for Wiregate Dashboard
 * Provides real-time updates replacing polling mechanisms
 * 
 * Features:
 * - Auto-reconnect with exponential backoff
 * - Heartbeat mechanism (ping every 30s)
 * - Subscription management
 * - Message routing to handlers
 * - Graceful fallback to polling on connection failure
 * - Session expiration detection
 */

import { DashboardConfigurationStore } from '@/stores/DashboardConfigurationStore.js'

class SecureWebSocketManager {
  constructor() {
    this.ws = null
    this.reconnectAttempts = 0
    this.maxReconnectAttempts = 5
    this.reconnectDelay = 1000 // Start with 1 second
    this.subscriptions = new Map() // channel -> { handler, options }
    this.messageHandlers = new Map()
    this.pingInterval = null
    this.lastPong = Date.now()
    this.connectionTimeout = 30000 // 30 seconds
    this.isConnecting = false
    this.isManualDisconnect = false
    this.connectionState = 'disconnected' // 'disconnected', 'connecting', 'connected'
    this.stateListeners = new Set()
  }

  /**
   * Get current connection state
   */
  getState() {
    return this.connectionState
  }

  /**
   * Add listener for connection state changes
   */
  onStateChange(callback) {
    this.stateListeners.add(callback)
    return () => this.stateListeners.delete(callback)
  }

  /**
   * Notify all state listeners
   */
  _notifyStateChange(newState) {
    this.connectionState = newState
    this.stateListeners.forEach(callback => {
      try {
        callback(newState)
      } catch (e) {
        console.error('Error in state change listener:', e)
      }
    })
  }

  /**
   * Build WebSocket URL with proper protocol
   */
  _getWebSocketUrl() {
    const store = DashboardConfigurationStore()
    const apiKey = store.getActiveCrossServer()
    
    if (apiKey && apiKey.host) {
      // Cross-server configuration
      const url = new URL(apiKey.host)
      const wsProtocol = url.protocol === 'https:' ? 'wss:' : 'ws:'
      return `${wsProtocol}//${url.host}/api/ws/dashboard`
    }
    
    // Same-origin connection
    const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:'
    
    // In development mode, connect directly to backend to avoid proxy WebSocket issues
    // Vite's proxy works for HTTP but has issues with WebSocket upgrades
    if (import.meta.env.MODE === 'development') {
      // Connect directly to backend server (bypassing Vite proxy)
      const backendPort = '8090'
      const backendHost = window.location.hostname
      return `${protocol}//${backendHost}:${backendPort}/api/ws/dashboard`
    }
    
    // Production mode: include the base path
    const basePath = window.location.pathname.replace(/\/+$/, '')
    return `${protocol}//${window.location.host}${basePath}/api/ws/dashboard`
  }

  /**
   * Connect to WebSocket server
   */
  connect() {
    if (this.isConnecting || (this.ws && this.ws.readyState === WebSocket.OPEN)) {
      console.debug('WebSocket already connected or connecting')
      return
    }

    this.isConnecting = true
    this.isManualDisconnect = false
    this._notifyStateChange('connecting')

    const wsUrl = this._getWebSocketUrl()
    console.log('WebSocket connecting to:', wsUrl)
    if (import.meta.env.MODE === 'development') {
      console.log('Development mode: Connecting directly to backend server (bypassing Vite proxy)')
      console.log('Backend server:', 'http://localhost:8090')
    }

    try {
      this.ws = new WebSocket(wsUrl)
    } catch (error) {
      console.error('WebSocket construction failed:', error)
      this.isConnecting = false
      this._notifyStateChange('disconnected')
      this.attemptReconnect()
      return
    }

    // Set connection timeout
    const connectionTimeout = setTimeout(() => {
      if (this.ws && this.ws.readyState === WebSocket.CONNECTING) {
        console.warn('WebSocket connection timeout')
        this.ws.close()
        this.isConnecting = false
        this._notifyStateChange('disconnected')
        this.attemptReconnect()
      }
    }, this.connectionTimeout)

    this.ws.onopen = () => {
      clearTimeout(connectionTimeout)
      console.log('WebSocket connected')
      this.isConnecting = false
      this.reconnectAttempts = 0
      this.reconnectDelay = 1000 // Reset delay
      this.lastPong = Date.now()
      this._notifyStateChange('connected')

      // Start heartbeat
      this.startHeartbeat()

      // Resubscribe to all channels
      this.subscriptions.forEach((subscription, channel) => {
        this._sendSubscribe(channel, subscription.options)
      })
    }

    this.ws.onmessage = (event) => {
      try {
        const message = JSON.parse(event.data)
        this._handleMessage(message)
      } catch (error) {
        console.error('Error parsing WebSocket message:', error)
      }
    }

    this.ws.onerror = (error) => {
      clearTimeout(connectionTimeout)
      // Only log errors if WebSocket is not already closed/closing
      // This prevents noise from errors during component unmount
      if (this.ws && this.ws.readyState !== WebSocket.CLOSED && this.ws.readyState !== WebSocket.CLOSING) {
        console.error('WebSocket error:', {
          error: error,
          type: error?.type,
          target: error?.target,
          url: wsUrl,
          readyState: this.ws.readyState,
          readyStateText: ['CONNECTING', 'OPEN', 'CLOSING', 'CLOSED'][this.ws.readyState]
        })
        // Log additional diagnostic info
        if (error?.target) {
          console.error('WebSocket target details:', {
            url: error.target.url,
            readyState: error.target.readyState,
            protocol: error.target.protocol,
            extensions: error.target.extensions
          })
        }
      } else {
        // Log error details even when closing
        const errorDetails = {
          type: error?.type,
          message: error?.message,
          target: error?.target ? {
            url: error.target.url,
            readyState: error.target.readyState,
            protocol: error.target.protocol
          } : null
        }
        console.warn('WebSocket error (connection closing):', errorDetails)
      }
    }

    this.ws.onclose = (event) => {
      clearTimeout(connectionTimeout)
      // Log detailed close information for debugging
      const closeInfo = {
        code: event.code,
        reason: event.reason || 'Normal closure',
        wasClean: event.wasClean,
        url: wsUrl
      }
      
      // Only log normal disconnects, not errors during component unmount
      if (!this.isManualDisconnect || event.code === 1000) {
        if (event.code !== 1000) {
          console.error('WebSocket disconnected unexpectedly:', JSON.stringify(closeInfo, null, 2))
          // Log additional diagnostic info
          if (this.ws) {
            console.error('WebSocket state at disconnect:', {
              readyState: this.ws.readyState,
              readyStateText: ['CONNECTING', 'OPEN', 'CLOSING', 'CLOSED'][this.ws.readyState],
              url: this.ws.url,
              protocol: this.ws.protocol,
              extensions: this.ws.extensions
            })
          }
        } else {
          console.log('WebSocket disconnected:', closeInfo)
        }
      } else {
        console.debug('WebSocket disconnected:', event.code, event.reason || 'Client disconnect')
      }
      this.isConnecting = false
      this.stopHeartbeat()
      this._notifyStateChange('disconnected')

      // Don't reconnect if manually disconnected
      if (this.isManualDisconnect) {
        return
      }

      // Don't reconnect if closed due to auth failure
      if (event.code === 1008) {
        if (event.reason && event.reason.includes('Authentication')) {
          console.log('WebSocket auth failed - session expired')
          const store = DashboardConfigurationStore()
          store.handleSessionExpiration()
          return
        }
        if (event.reason && event.reason.includes('Too many connections')) {
          console.warn('WebSocket rate limited')
          // Longer backoff for rate limiting
          this.reconnectDelay = Math.min(this.reconnectDelay * 4, 60000)
        }
      }

      this.attemptReconnect()
    }
  }

  /**
   * Handle incoming WebSocket message
   */
  _handleMessage(message) {
    const { type, channel } = message

    // Handle system messages
    switch (type) {
      case 'pong':
        this.lastPong = Date.now()
        return

      case 'connected':
        console.log('WebSocket authenticated:', message.data)
        return

      case 'subscribed':
        console.log('Subscribed to channel:', message.channel)
        return

      case 'unsubscribed':
        console.log('Unsubscribed from channel:', message.channel)
        return

      case 'error':
        console.error('WebSocket error:', message.message)
        if (message.message.includes('Rate limit')) {
          this._handleRateLimit()
        }
        return
    }

    // Route to handler based on message type
    const handler = this.messageHandlers.get(type)
    if (handler) {
      try {
        handler(message.data, message)
      } catch (error) {
        console.error(`Error in handler for ${type}:`, error)
      }
    }
  }

  /**
   * Handle rate limit response
   */
  _handleRateLimit() {
    // Exponential backoff on rate limit
    this.reconnectDelay = Math.min(this.reconnectDelay * 2, 30000)
    console.warn(`Rate limited, backoff delay: ${this.reconnectDelay}ms`)
  }

  /**
   * Start heartbeat mechanism
   */
  startHeartbeat() {
    this.stopHeartbeat()
    
    // Send ping every 30 seconds
    this.pingInterval = setInterval(() => {
      if (this.ws && this.ws.readyState === WebSocket.OPEN) {
        // Check if we got a pong recently (within 60 seconds)
        if (Date.now() - this.lastPong > 60000) {
          console.warn('WebSocket heartbeat timeout - reconnecting')
          this.ws.close(1000, 'Heartbeat timeout')
          return
        }

        this._send({ action: 'ping' })
      }
    }, 30000)
  }

  /**
   * Stop heartbeat mechanism
   */
  stopHeartbeat() {
    if (this.pingInterval) {
      clearInterval(this.pingInterval)
      this.pingInterval = null
    }
  }

  /**
   * Send message to WebSocket server
   */
  _send(data) {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      try {
        this.ws.send(JSON.stringify(data))
        return true
      } catch (error) {
        // Handle errors during send (connection may have closed)
        console.debug('Error sending WebSocket message:', error)
        return false
      }
    }
    return false
  }

  /**
   * Send subscribe message
   */
  _sendSubscribe(channel, options = {}) {
    return this._send({
      action: 'subscribe',
      channel: channel,
      ...options
    })
  }

  /**
   * Subscribe to a channel
   * @param {string} channel - Channel name
   * @param {function} handler - Message handler
   * @param {object} options - Additional options (e.g., configurationName)
   */
  subscribe(channel, handler, options = {}) {
    // Store subscription
    this.subscriptions.set(channel, { handler, options })
    this.messageHandlers.set(channel, handler)

    // Also handle message type variants
    if (channel === 'configurations') {
      this.messageHandlers.set('configurations_update', handler)
    }

    // Send subscribe if connected
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this._sendSubscribe(channel, options)
    }

    // Connect if not already connected
    if (!this.ws || this.ws.readyState === WebSocket.CLOSED) {
      this.connect()
    }

    return () => this.unsubscribe(channel)
  }

  /**
   * Unsubscribe from a channel
   */
  unsubscribe(channel) {
    this.subscriptions.delete(channel)
    this.messageHandlers.delete(channel)

    // Remove variant handlers
    if (channel === 'configurations') {
      this.messageHandlers.delete('configurations_update')
    }

    // Only send unsubscribe if WebSocket is open
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      try {
        this._send({
          action: 'unsubscribe',
          channel: channel
        })
      } catch (error) {
        // Silently handle errors during unsubscribe (connection may be closing)
        console.debug('Error unsubscribing from channel:', channel, error)
      }
    }

    // Disconnect if no more subscriptions
    if (this.subscriptions.size === 0) {
      this.disconnect()
    }
  }

  /**
   * Attempt to reconnect with exponential backoff
   */
  attemptReconnect() {
    if (this.isManualDisconnect) {
      return
    }

    if (this.reconnectAttempts >= this.maxReconnectAttempts) {
      console.error('Max WebSocket reconnection attempts reached')
      this._notifyStateChange('disconnected')
      return
    }

    this.reconnectAttempts++
    const delay = this.reconnectDelay * this.reconnectAttempts

    console.log(`WebSocket reconnecting in ${delay}ms (attempt ${this.reconnectAttempts}/${this.maxReconnectAttempts})`)
    
    setTimeout(() => {
      if (!this.isManualDisconnect && this.subscriptions.size > 0) {
        this.connect()
      }
    }, delay)
  }

  /**
   * Disconnect from WebSocket server
   */
  disconnect() {
    this.isManualDisconnect = true
    this.stopHeartbeat()
    
    if (this.ws) {
      // Only close if WebSocket is in a state that allows closing
      // WebSocket states: CONNECTING (0), OPEN (1), CLOSING (2), CLOSED (3)
      const readyState = this.ws.readyState
      if (readyState === WebSocket.OPEN || readyState === WebSocket.CONNECTING) {
        try {
          this.ws.close(1000, 'Client disconnect')
        } catch (error) {
          // Silently handle errors during disconnect (connection may already be closed)
          console.debug('Error closing WebSocket:', error)
        }
      }
      this.ws = null
    }

    this._notifyStateChange('disconnected')
  }

  /**
   * Check if WebSocket is connected
   */
  isConnected() {
    return this.ws && this.ws.readyState === WebSocket.OPEN
  }

  /**
   * Reset reconnection state (call after successful auth)
   */
  reset() {
    this.reconnectAttempts = 0
    this.reconnectDelay = 1000
    this.isManualDisconnect = false
    
    // Reconnect if we have subscriptions
    if (this.subscriptions.size > 0 && !this.isConnected()) {
      this.connect()
    }
  }
}

// Export singleton instance
export const wsManager = new SecureWebSocketManager()

// Export class for testing
export { SecureWebSocketManager }

