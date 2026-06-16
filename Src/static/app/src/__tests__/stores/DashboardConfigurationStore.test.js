/**
 * Tests for DashboardConfigurationStore
 *
 * Verifies: dashboard configuration fetching, signOut flow, interval
 * management, session expiration, cross-server persistence, and
 * message queue.
 */
import { describe, expect, it, beforeEach, vi } from 'vitest'
import { setActivePinia, createPinia } from 'pinia'
import { http, HttpResponse } from 'msw'
import { server } from '../setup.js'
import { mockRouter } from '../setup.js'

// Mock locale (called in store state and actions)
vi.mock('@/utilities/locale.js', () => ({
	GetLocale: (key) => key
}))

// Mock websocket manager — use vi.hoisted because vi.mock is hoisted above imports
const { mockDisconnect, mockReset, mockOnStateChange, mockIsConnected } = vi.hoisted(() => ({
	mockDisconnect: vi.fn(),
	mockReset: vi.fn(),
	mockOnStateChange: vi.fn(),
	mockIsConnected: vi.fn(() => false)
}))

vi.mock('@/utilities/websocket.js', () => ({
	wsManager: {
		disconnect: mockDisconnect,
		reset: mockReset,
		onStateChange: mockOnStateChange,
		isConnected: mockIsConnected
	}
}))

import { DashboardConfigurationStore } from '@/stores/DashboardConfigurationStore.js'

const createStore = () => {
	const pinia = createPinia()
	setActivePinia(pinia)
	const store = DashboardConfigurationStore()
	store.initCrossServerConfiguration()
	// Provide $router (normally injected by Vue Router plugin)
	store.$router = mockRouter
	return store
}

beforeEach(() => {
	vi.stubEnv('MODE', 'development')
	window.localStorage.clear()
	mockRouter.push.mockClear()
	mockRouter.replace.mockClear()
	mockRouter.go.mockClear()
	mockDisconnect.mockClear()
	mockReset.mockClear()
	mockOnStateChange.mockClear()
	mockIsConnected.mockClear()
})

describe('getConfiguration', () => {
	it('fetches and stores dashboard configuration', async () => {
		const store = createStore()

		server.use(
			http.get('/api/getDashboardConfiguration', () =>
				HttpResponse.json({
					status: true,
					data: { theme: 'dark', language: 'en', port: '51820' }
				})
			)
		)

		expect(store.Configuration).toBeUndefined()
		await store.getConfiguration()
		expect(store.Configuration).toEqual({
			theme: 'dark',
			language: 'en',
			port: '51820'
		})
	})

	it('does not update Configuration on failed response', async () => {
		const store = createStore()

		server.use(
			http.get('/api/getDashboardConfiguration', () =>
				HttpResponse.json({ status: false })
			)
		)

		await store.getConfiguration()
		expect(store.Configuration).toBeUndefined()
	})

	it('sets and clears loading.configuration', async () => {
		const store = createStore()

		server.use(
			http.get('/api/getDashboardConfiguration', () =>
				HttpResponse.json({ status: true, data: {} })
			)
		)

		const promise = store.getConfiguration()
		expect(store.loading.configuration).toBe(true)
		await promise
		expect(store.loading.configuration).toBe(false)
	})
})

describe('signOut', () => {
	it('clears state and redirects to signin', async () => {
		const store = createStore()

		server.use(
			http.get('/api/signout', () =>
				HttpResponse.json({ status: true })
			)
		)

		// Set some state first
		store.ActiveServerConfiguration = 'some-key'

		await store.signOut()

		expect(mockDisconnect).toHaveBeenCalled()
		expect(mockRouter.go).toHaveBeenCalledWith('/signin')
	})
})

describe('Interval management', () => {
	it('registers and unregisters intervals', () => {
		const store = createStore()

		const id1 = 1
		const id2 = 2

		store.registerInterval(id1)
		store.registerInterval(id2)
		expect(store.registeredIntervals.size).toBe(2)

		store.unregisterInterval(id1)
		expect(store.registeredIntervals.size).toBe(1)
		expect(store.registeredIntervals.has(id2)).toBe(true)
	})

	it('handles falsy interval IDs gracefully', () => {
		const store = createStore()

		expect(() => store.registerInterval(null)).not.toThrow()
		expect(() => store.registerInterval(undefined)).not.toThrow()
		expect(store.registeredIntervals.size).toBe(0)
	})

	it('stopAllIntervals clears all registered intervals', () => {
		const store = createStore()

		const clearSpy = vi.spyOn(window, 'clearInterval')

		const id1 = 100
		const id2 = 200
		store.registerInterval(id1)
		store.registerInterval(id2)

		store.stopAllIntervals()

		expect(clearSpy).toHaveBeenCalledWith(id1)
		expect(clearSpy).toHaveBeenCalledWith(id2)
		expect(store.registeredIntervals.size).toBe(0)

		clearSpy.mockRestore()
	})

	it('clears Peers.RefreshInterval on stopAllIntervals', () => {
		const store = createStore()

		store.Peers.RefreshInterval = 999
		const clearSpy = vi.spyOn(window, 'clearInterval')

		store.stopAllIntervals()

		expect(clearSpy).toHaveBeenCalledWith(999)
		expect(store.Peers.RefreshInterval).toBeUndefined()

		clearSpy.mockRestore()
	})
})

describe('Session expiration', () => {
	it('handleSessionExpiration sets flag and cleans up', () => {
		const store = createStore()
		store.sessionExpired = false

		store.handleSessionExpiration()

		expect(store.sessionExpired).toBe(true)
		expect(mockDisconnect).toHaveBeenCalled()
	})

	it('handleSessionExpiration is idempotent', () => {
		const store = createStore()
		store.sessionExpired = true

		store.handleSessionExpiration()

		// disconnect should NOT be called again since sessionExpired was already true
		expect(mockDisconnect).not.toHaveBeenCalled()
	})

	it('resetSessionExpired clears flag and resets WebSocket', () => {
		const store = createStore()
		store.sessionExpired = true

		store.resetSessionExpired()

		expect(store.sessionExpired).toBe(false)
		expect(mockReset).toHaveBeenCalled()
	})
})

describe('Cross-server configuration', () => {
	it('addCrossServerConfiguration adds a new server entry', () => {
		const store = createStore()
		const initialCount = Object.keys(store.CrossServerConfiguration.ServerList).length

		store.addCrossServerConfiguration()
		expect(Object.keys(store.CrossServerConfiguration.ServerList).length).toBe(initialCount + 1)
	})

	it('deleteCrossServerConfiguration removes a server entry', () => {
		const store = createStore()
		store.addCrossServerConfiguration()
		const keys = Object.keys(store.CrossServerConfiguration.ServerList)
		const keyToRemove = keys[0]

		store.deleteCrossServerConfiguration(keyToRemove)
		expect(store.CrossServerConfiguration.ServerList[keyToRemove]).toBeUndefined()
	})

	it('setActiveCrossServer and getActiveCrossServer work together', () => {
		const store = createStore()
		const key = 'test-key'
		store.CrossServerConfiguration.ServerList[key] = {
			host: 'https://test.example.com',
			apiKey: 'api-secret',
			active: false
		}

		store.setActiveCrossServer(key)
		expect(store.ActiveServerConfiguration).toBe(key)

		const active = store.getActiveCrossServer()
		expect(active.host).toBe('https://test.example.com')
		expect(active.apiKey).toBe('api-secret')
	})

	it('getActiveCrossServer returns undefined when no active server', () => {
		const store = createStore()
		store.ActiveServerConfiguration = undefined
		expect(store.getActiveCrossServer()).toBeUndefined()
	})

	it('removeActiveCrossServer clears the active server', () => {
		const store = createStore()
		store.ActiveServerConfiguration = 'some-key'

		store.removeActiveCrossServer()
		expect(store.ActiveServerConfiguration).toBeUndefined()
	})

	it('reads cross-server config from localStorage on init', () => {
		// Pre-populate localStorage
		window.localStorage.setItem('CrossServerConfiguration', JSON.stringify({
			Enable: true,
			ServerList: {
				'key1': { host: 'https://server1.com', apiKey: 'abc', active: false }
			}
		}))

		const store = createStore()
		expect(store.CrossServerConfiguration.Enable).toBe(true)
		expect(store.CrossServerConfiguration.ServerList.key1.host).toBe('https://server1.com')
	})

	it('handles corrupted localStorage gracefully', () => {
		window.localStorage.setItem('CrossServerConfiguration', 'not-valid-json')
		expect(() => createStore()).not.toThrow()
	})
})

describe('Message queue', () => {
	it('newMessage adds a message to the queue', () => {
		const store = createStore()
		const initialCount = store.Messages.length

		store.newMessage('Test', 'Hello World', 'info')

		expect(store.Messages.length).toBe(initialCount + 1)
		const msg = store.Messages[store.Messages.length - 1]
		expect(msg.from).toBe('Test')
		expect(msg.content).toBe('Hello World')
		expect(msg.type).toBe('info')
		expect(msg.show).toBe(true)
		expect(msg.id).toBeDefined()
	})
})

describe('applyLocale', () => {
	it('returns key unchanged when Locale is null', () => {
		const store = createStore()
		store.Locale = null
		expect(store.applyLocale('SomeText')).toBe('SomeText')
	})

	it('returns key unchanged when no match', () => {
		const store = createStore()
		store.Locale = { 'Hello': 'Hola' }
		expect(store.applyLocale('Goodbye')).toBe('Goodbye')
	})

	it('returns translated value on exact match', () => {
		const store = createStore()
		store.Locale = { 'Hello': 'Hola' }
		expect(store.applyLocale('Hello')).toBe('Hola')
	})
})

describe('WebSocket state listener', () => {
	it('initWebSocketStateListener registers a state change callback', () => {
		const store = createStore()

		store.initWebSocketStateListener()

		expect(mockOnStateChange).toHaveBeenCalled()
	})
})
