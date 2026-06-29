/**
 * Tests for WireguardConfigurationsStore
 *
 * Verifies state management for WireGuard configurations, peer rate limits,
 * interface schedulers, and IP/key validation helpers.
 */
import { describe, expect, it, beforeEach, vi } from 'vitest'
import { setActivePinia, createPinia } from 'pinia'
import { http, HttpResponse } from 'msw'
import { server } from '../setup.js'

// Mock locale utility (called in store state initialization)
vi.mock('@/utilities/locale.js', () => ({
	GetLocale: (key) => key
}))

import { WireguardConfigurationsStore } from '@/stores/WireguardConfigurationsStore.js'

const createStore = () => {
	const pinia = createPinia()
	setActivePinia(pinia)
	return WireguardConfigurationsStore()
}

beforeEach(() => {
	vi.stubEnv('MODE', 'development')
})

describe('getConfigurations', () => {
	it('fetches and populates configurations on success', async () => {
		const store = createStore()

		server.use(
			http.get('/api/getConfigurations', () =>
				HttpResponse.json({
					status: true,
					data: [
						{ Name: 'wg0', Address: '10.0.0.1/24', Protocol: 'wg' },
						{ Name: 'home-vpn', Address: '192.168.1.1/24', Protocol: 'awg' }
					]
				})
			)
		)

		expect(store.Configurations).toHaveLength(0)
		await store.getConfigurations()
		expect(store.Configurations).toHaveLength(2)
		expect(store.Configurations[0].Name).toBe('wg0')
		expect(store.Configurations[1].Protocol).toBe('awg')
	})

	it('does not update Configurations on failed response', async () => {
		const store = createStore()

		server.use(
			http.get('/api/getConfigurations', () =>
				HttpResponse.json({ status: false, message: 'error' })
			)
		)

		await store.getConfigurations()
		expect(store.Configurations).toHaveLength(0)
	})

	it('does not update Configurations when response data is not an array', async () => {
		const store = createStore()

		server.use(
			http.get('/api/getConfigurations', () =>
				HttpResponse.json({ status: true, data: 'not-an-array' })
			)
		)

		await store.getConfigurations()
		expect(store.Configurations).toHaveLength(0)
	})

	it('sets loading state during fetch', async () => {
		const store = createStore()

		server.use(
			http.get('/api/getConfigurations', () =>
				HttpResponse.json({ status: true, data: [] })
			)
		)

		const promise = store.getConfigurations()
		expect(store.loading).toBe(true)
		await promise
		expect(store.loading).toBe(false)
	})
})

describe('getPeerSettings', () => {
	it('fetches peer settings with interface and peer_key params', async () => {
		const store = createStore()

		let capturedParams = null
		server.use(
			http.get('/api/get_peer_settings', ({ request }) => {
				capturedParams = new URL(request.url).searchParams
				return HttpResponse.json({
					status: true,
					data: { enabled: true, persistent_keepalive: 25 }
				})
			})
		)

		const result = await store.getPeerSettings('wg0', 'peer-key-abc')
		expect(result.enabled).toBe(true)
		expect(result.persistent_keepalive).toBe(25)
		expect(capturedParams.get('interface')).toBe('wg0')
		expect(capturedParams.get('peer_key')).toBe('peer-key-abc')
	})

	it('throws on failed response', async () => {
		const store = createStore()

		server.use(
			http.get('/api/get_peer_settings', () =>
				HttpResponse.json({ status: false, message: 'Not found' })
			)
		)

		await expect(store.getPeerSettings('wg0', 'missing-key')).rejects.toThrow()
	})
})

describe('Peer rate limit management', () => {
	it('fetchPeerRateLimit populates rate limits on success', async () => {
		const store = createStore()

		server.use(
			http.get('/api/get_peer_rate_limit', () =>
				HttpResponse.json({
					status: true,
					data: { upload_rate: 5000, download_rate: 10000, scheduler_type: 'fq_codel' }
				})
			)
		)

		await store.fetchPeerRateLimit('wg0', 'peer-key')
		expect(store.peerRateLimits['peer-key']).toEqual({
			upload_rate: 5000,
			download_rate: 10000,
			scheduler_type: 'fq_codel'
		})
		expect(store.fetchingRateLimit).toBe(false)
	})

	it('fetchPeerRateLimit sets defaults on "not found" error', async () => {
		const store = createStore()

		server.use(
			http.get('/api/get_peer_rate_limit', () =>
				HttpResponse.json({ status: false, message: 'Peer not found' })
			)
		)

		await store.fetchPeerRateLimit('wg0', 'peer-key')
		expect(store.peerRateLimits['peer-key']).toEqual({
			upload_rate: 0,
			download_rate: 0,
			scheduler_type: 'htb'
		})
	})

	it('fetchPeerRateLimit sets defaults on other errors', async () => {
		const store = createStore()

		server.use(
			http.get('/api/get_peer_rate_limit', () =>
				HttpResponse.json({ status: false, message: 'Server error' })
			)
		)

		await store.fetchPeerRateLimit('wg0', 'peer-key')
		expect(store.peerRateLimits['peer-key']).toEqual({
			upload_rate: 0,
			download_rate: 0,
			scheduler_type: 'htb'
		})
	})

	it('setPeerRateLimit updates local state on success', async () => {
		const store = createStore()

		server.use(
			http.post('/api/set_peer_rate_limit', () =>
				HttpResponse.json({ status: true })
			)
		)

		await store.setPeerRateLimit('wg0', 'peer-key', 2000, 4000, 'htb')
		expect(store.peerRateLimits['peer-key']).toEqual({
			upload_rate: 2000,
			download_rate: 4000,
			scheduler_type: 'htb'
		})
	})

	it('removePeerRateLimit resets to zeros', async () => {
		const store = createStore()

		server.use(
			http.post('/api/remove_peer_rate_limit', () =>
				HttpResponse.json({ status: true })
			)
		)

		// Set initial state
		store.peerRateLimits['peer-key'] = { upload_rate: 5000, download_rate: 5000 }
		await store.removePeerRateLimit('wg0', 'peer-key')
		expect(store.peerRateLimits['peer-key']).toEqual({
			upload_rate: 0,
			download_rate: 0
		})
	})
})

describe('getInterfaceScheduler', () => {
	it('fetches and stores interface scheduler', async () => {
		const store = createStore()

		server.use(
			http.get('/api/get_interface_scheduler', () =>
				HttpResponse.json({
					status: true,
					data: { scheduler_type: 'fq_codel', locked: true }
				})
			)
		)

		const result = await store.getInterfaceScheduler('wg0')
		expect(result.scheduler_type).toBe('fq_codel')
		expect(result.locked).toBe(true)
		expect(store.interfaceSchedulers['wg0']).toEqual({
			scheduler_type: 'fq_codel',
			locked: true
		})
	})

	it('uses defaults when data fields are missing', async () => {
		const store = createStore()

		server.use(
			http.get('/api/get_interface_scheduler', () =>
				HttpResponse.json({ status: true, data: {} })
			)
		)

		const result = await store.getInterfaceScheduler('wg0')
		expect(result.scheduler_type).toBe('htb')
		expect(result.locked).toBe(false)
	})
})

describe('State defaults', () => {
	it('initializes with empty configurations', () => {
		const store = createStore()
		expect(store.Configurations).toEqual([])
		expect(store.loading).toBe(false)
		expect(store.searchString).toBe('')
	})

	it('has PeerScheduleJobs dropdown definitions', () => {
		const store = createStore()
		expect(store.PeerScheduleJobs.dropdowns.Field).toHaveLength(5)
		expect(store.PeerScheduleJobs.dropdowns.Operator).toHaveLength(4)
		expect(store.PeerScheduleJobs.dropdowns.Action).toHaveLength(4)
	})
})
