/**
 * Reusable MSW handlers for Wiregate API endpoints.
 *
 * Each handler returns a consistent JSON envelope:
 *   { status: true/false, data: ..., message: "..." }
 *
 * Callers can override responses per-test via server.use().
 */
import { http, HttpResponse } from 'msw'

const API_BASE = '/api'

// --- Default successful responses ---

const defaultHandlers = [
	// CSRF token
	http.get(`${API_BASE}/csrf-token`, () => {
		return HttpResponse.json({
			status: true,
			data: { csrf_token: 'test-csrf-token-abc123' }
		})
	}),

	// Validate authentication
	http.get(`${API_BASE}/validateAuthentication`, () => {
		return HttpResponse.json({ status: true })
	}),

	// Dashboard configuration
	http.get(`${API_BASE}/getDashboardConfiguration`, () => {
		return HttpResponse.json({
			status: true,
			data: {
				theme: 'dark',
				language: 'en',
				ip_address: '0.0.0.0',
				port: '51820',
				autostart: true,
				configuration_path: '/etc/wireguard'
			}
		})
	}),

	// WireGuard configurations list
	http.get(`${API_BASE}/getConfigurations`, () => {
		return HttpResponse.json({
			status: true,
			data: [
				{
					Name: 'wg0',
					Address: '10.0.0.1/24',
					ListenPort: 51820,
					PrivateKey: 'abc123...',
					PublicKey: 'xyz789...',
					Protocol: 'wg',
					Enabled: true,
					Peers: []
				}
			]
		})
	}),

	// Peer rate limit - GET
	http.get(`${API_BASE}/get_peer_rate_limit`, () => {
		return HttpResponse.json({
			status: true,
			data: {
				upload_rate: 1000,
				download_rate: 1000,
				scheduler_type: 'htb'
			}
		})
	}),

	// Peer rate limit - POST (set)
	http.post(`${API_BASE}/set_peer_rate_limit`, () => {
		return HttpResponse.json({ status: true })
	}),

	// Peer rate limit - POST (remove)
	http.post(`${API_BASE}/remove_peer_rate_limit`, () => {
		return HttpResponse.json({ status: true })
	}),

	// Interface scheduler
	http.get(`${API_BASE}/get_interface_scheduler`, () => {
		return HttpResponse.json({
			status: true,
			data: {
				scheduler_type: 'htb',
				locked: false
			}
		})
	}),

	// Peer settings
	http.get(`${API_BASE}/get_peer_settings`, () => {
		return HttpResponse.json({
			status: true,
			data: { enabled: true }
		})
	}),

	// Signout
	http.get(`${API_BASE}/signout`, () => {
		return HttpResponse.json({ status: true })
	})
]

export { defaultHandlers }
