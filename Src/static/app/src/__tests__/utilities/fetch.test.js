/**
 * Tests for utilities/fetch.js — the most critical file in the frontend.
 */
import { describe, expect, it, beforeEach, vi } from 'vitest'
import { setActivePinia, createPinia } from 'pinia'
import { http, HttpResponse } from 'msw'
import { server } from '../setup.js'
import { mockRouter } from '../setup.js'

// Mock locale before importing any store that calls GetLocale in state()
vi.mock('@/utilities/locale.js', () => ({
	GetLocale: (key) => key
}))

import { DashboardConfigurationStore } from '@/stores/DashboardConfigurationStore.js'
import {
	fetchGet, fetchPost, fetchPut, fetchDelete,
	fetchDownload, fetchUpload, fetchExternal,
	getUrl, clearCsrfToken, refreshCsrfToken
} from '@/utilities/fetch.js'

// Helper: create a fresh Pinia + store for each test
const createStore = () => {
	const pinia = createPinia()
	setActivePinia(pinia)
	return DashboardConfigurationStore()
}

// Always reset to development mode and clean CSRF state between tests
beforeEach(() => {
	vi.stubEnv('MODE', 'development')
	clearCsrfToken()
	mockRouter.push.mockClear()
	mockRouter.replace.mockClear()
	mockRouter.go.mockClear()
})

describe('getUrl', () => {
	it('returns relative URL in development mode', () => {
		createStore()
		const result = getUrl('/api/test')
		expect(result).toBe('/api/test')
	})

	it('uses cross-server host when active', () => {
		const store = createStore()
		const key = 'server-key'
		store.CrossServerConfiguration = {
			Enable: true,
			ServerList: {
				[key]: { host: 'https://remote.example.com', apiKey: 'abc', active: true }
			}
		}
		store.ActiveServerConfiguration = key

		const result = getUrl('/api/test')
		expect(result).toBe('https://remote.example.com/api/test')
	})

	it('prepends base path in production mode with no cross-server', () => {
		// Fresh store with no cross-server configured
		createStore()
		vi.stubEnv('MODE', 'production')

		const originalLocation = window.location
		Object.defineProperty(window, 'location', {
			value: {
				get protocol() { return 'https:' },
				get host() { return 'example.com' },
				get pathname() { return '/static/app/dist/' },
				get href() { return 'https://example.com/static/app/dist/' }
			},
			writable: true,
			configurable: true
		})

		const result = getUrl('/api/test')
		expect(result).toBe('https://example.com/static/app/dist/api/test')

		Object.defineProperty(window, 'location', {
			value: originalLocation,
			writable: true,
			configurable: true
		})
	})
})

describe('fetchGet', () => {
	it('returns parsed JSON on success', async () => {
		createStore()

		server.use(
			http.get('/api/getConfigurations', () =>
				HttpResponse.json({ status: true, data: [{ Name: 'wg0' }] })
			)
		)

		const result = await fetchGet('/api/getConfigurations')
		expect(result.status).toBe(true)
		expect(result.data).toHaveLength(1)
		expect(result.data[0].Name).toBe('wg0')
	})

	it('serializes query parameters', async () => {
		createStore()

		let capturedUrl = ''
		server.use(
			http.get('/api/test', ({ request }) => {
				capturedUrl = request.url
				return HttpResponse.json({ status: true })
			})
		)

		await fetchGet('/api/test', { key: 'value', foo: 'bar' })
		expect(capturedUrl).toContain('key=value')
		expect(capturedUrl).toContain('foo=bar')
	})

	it('handles 401 by redirecting to signin', async () => {
		const store = createStore()

		server.use(
			http.get('/api/test', () => new HttpResponse(null, { status: 401 }))
		)

		const result = await fetchGet('/api/test')
		expect(result.status).toBe(false)
		expect(result.message).toBe('Session expired')
		expect(store.sessionExpired).toBe(true)
		expect(mockRouter.push).toHaveBeenCalledWith({ path: '/signin' })
	})

	it('handles 429 with retry_after by redirecting to /429', async () => {
		createStore()

		server.use(
			http.get('/api/test429', () =>
				HttpResponse.json({ data: { retry_after: 60 } }, { status: 429 })
			)
		)

		const result = await fetchGet('/api/test429')
		expect(result.status).toBe(false)
		expect(result.message).toBe('Rate limit exceeded')
		// Wait for the async router.push inside the then() callback
		await vi.waitFor(() => {
			expect(mockRouter.push).toHaveBeenCalled()
		})
	})

	it('handles 429 without retry_after', async () => {
		createStore()

		server.use(
			http.get('/api/test429b', () => new HttpResponse(null, { status: 429 }))
		)

		const result = await fetchGet('/api/test429b')
		expect(result.status).toBe(false)
		await vi.waitFor(() => {
			expect(mockRouter.push).toHaveBeenCalled()
		})
	})

	it('blocks calls when session is expired', async () => {
		const store = createStore()
		store.sessionExpired = true

		const result = await fetchGet('/api/some-protected-route')
		expect(result.status).toBe(false)
		expect(result.message).toBe('Session expired')
	})

	it('allows authenticate when session expired', async () => {
		const store = createStore()
		store.sessionExpired = true

		server.use(
			http.get('/api/authenticate', () =>
				HttpResponse.json({ status: true })
			)
		)

		const result = await fetchGet('/api/authenticate')
		expect(result.status).toBe(true)
	})

	it('allows validateAuthentication when session expired', async () => {
		const store = createStore()
		store.sessionExpired = true

		server.use(
			http.get('/api/validateAuthentication', () =>
				HttpResponse.json({ status: true })
			)
		)

		const result = await fetchGet('/api/validateAuthentication')
		expect(result.status).toBe(true)
	})

	it('invokes callback with parsed response', async () => {
		createStore()

		server.use(
			http.get('/api/test-cb', () =>
				HttpResponse.json({ status: true, data: 'hello' })
			)
		)

		let callbackData = null
		await fetchGet('/api/test-cb', undefined, (res) => { callbackData = res })

		expect(callbackData).toEqual({ status: true, data: 'hello' })
	})

	it('handles network errors gracefully', async () => {
		createStore()

		server.use(
			http.get('/api/neterr', () => HttpResponse.error())
		)

		const result = await fetchGet('/api/neterr')
		expect(result.status).toBe(false)
		expect(mockRouter.push).toHaveBeenCalledWith({ path: '/signin' })
	})

	it('detects session expiration via validateAuthentication body', async () => {
		const store = createStore()

		server.use(
			http.get('/api/validateAuthentication', () =>
				HttpResponse.json({ status: false, message: 'expired' })
			)
		)

		await fetchGet('/api/validateAuthentication')
		expect(store.sessionExpired).toBe(true)
	})
})

describe('fetchPost (and state-changing methods)', () => {
	it('sends POST with JSON body and includes CSRF token', async () => {
		const store = createStore()

		server.use(
			http.get('/api/csrf-token', () =>
				HttpResponse.json({ status: true, data: { csrf_token: 'csrf-post-test' } })
			)
		)

		let capturedBody = null
		let capturedCsrf = null
		server.use(
			http.post('/api/addConfiguration', async ({ request }) => {
				capturedBody = await request.json()
				capturedCsrf = request.headers.get('X-CSRF-Token')
				return HttpResponse.json({ status: true })
			})
		)

		const result = await fetchPost('/api/addConfiguration', { Name: 'wg0' })
		expect(result.status).toBe(true)
		expect(capturedBody).toEqual({ Name: 'wg0' })
		expect(capturedCsrf).toBe('csrf-post-test')
	})

	it('retries with fresh CSRF token on 403', async () => {
		const store = createStore()

		let csrfCallCount = 0
		server.use(
			http.get('/api/csrf-token', () => {
				csrfCallCount++
				return HttpResponse.json({
					status: true,
					data: { csrf_token: `token-${csrfCallCount}` }
				})
			})
		)

		let attemptCount = 0
		server.use(
			http.post('/api/test-csrf-retry', ({ request }) => {
				attemptCount++
				if (attemptCount === 1) {
					return HttpResponse.json(
						{ message: 'CSRF token invalid' },
						{ status: 403 }
					)
				}
				return HttpResponse.json({ status: true })
			})
		)

		const result = await fetchPost('/api/test-csrf-retry', { data: 'test' })
		expect(result.status).toBe(true)
		expect(csrfCallCount).toBe(2) // initial + refresh
	})

	it('blocks state-changing calls when session expired', async () => {
		const store = createStore()
		store.sessionExpired = true

		const result = await fetchPost('/api/test-blocked', { data: 'test' })
		expect(result.status).toBe(false)
		expect(result.message).toBe('Session expired')
	})

	it('handles 401 on POST signin redirect', async () => {
		const store = createStore()

		server.use(
			http.post('/api/test-401', () =>
				new HttpResponse(null, { status: 401 })
			)
		)

		await fetchPost('/api/test-401', { data: 'test' })
		expect(store.sessionExpired).toBe(true)
		expect(mockRouter.push).toHaveBeenCalledWith({ path: '/signin' })
	})
})

describe('fetchPut and fetchDelete', () => {
	it('fetchPut sends PUT request', async () => {
		createStore()
		let method = ''
		server.use(
			http.put('/api/updateConfiguration', ({ request }) => {
				method = request.method
				return HttpResponse.json({ status: true })
			})
		)

		const result = await fetchPut('/api/updateConfiguration', { Name: 'updated' })
		expect(result.status).toBe(true)
		expect(method).toBe('PUT')
	})

	it('fetchDelete sends DELETE request', async () => {
		createStore()
		let method = ''
		server.use(
			http.delete('/api/deleteConfiguration', ({ request }) => {
				method = request.method
				return HttpResponse.json({ status: true })
			})
		)

		const result = await fetchDelete('/api/deleteConfiguration', { Name: 'wg0' })
		expect(result.status).toBe(true)
		expect(method).toBe('DELETE')
	})
})

describe('fetchDownload', () => {
	it('returns Response object on success', async () => {
		createStore()
		server.use(
			http.get('/api/downloadConfigurationBackup', () =>
				new HttpResponse('binary-data', {
					headers: { 'Content-Type': 'application/zip' }
				})
			)
		)

		const response = await fetchDownload('/api/downloadConfigurationBackup')
		expect(response).toBeInstanceOf(Response)
		expect(response.ok).toBe(true)
	})

	it('returns null on 401', async () => {
		const store = createStore()
		server.use(
			http.get('/api/download-401', () =>
				new HttpResponse(null, { status: 401 })
			)
		)

		const result = await fetchDownload('/api/download-401')
		expect(result).toBeNull()
		expect(store.sessionExpired).toBe(true)
	})

	it('returns null on 429', async () => {
		createStore()
		server.use(
			http.get('/api/download-429', () =>
				new HttpResponse(null, { status: 429 })
			)
		)

		const result = await fetchDownload('/api/download-429')
		expect(result).toBeNull()
	})

	it('returns null when session expired', async () => {
		const store = createStore()
		store.sessionExpired = true

		const result = await fetchDownload('/api/download-expired')
		expect(result).toBeNull()
	})
})

describe('fetchUpload', () => {
	it('sends multipart/form-data upload', async () => {
		createStore()
		const formData = new FormData()
		formData.append('file', new Blob(['test']), 'test.conf')

		server.use(
			http.post('/api/uploadConfigurationBackup', () =>
				HttpResponse.json({ status: true })
			)
		)

		const result = await fetchUpload('/api/uploadConfigurationBackup', formData)
		expect(result.status).toBe(true)
	})
})

describe('fetchExternal', () => {
	it('returns parsed JSON for external URLs', async () => {
		server.use(
			http.get('https://external.example.com/api/data', () =>
				HttpResponse.json('external')
			)
		)

		const result = await fetchExternal('https://external.example.com/api/data')
		expect(result.status).toBe(true)
		expect(result.data).toBe('external')
	})

	it('handles timeout', async () => {
		server.use(
			http.get('https://slow.example.com/api/data', async () => {
				await new Promise(r => setTimeout(r, 200))
				return HttpResponse.json({ ok: true })
			})
		)

		const result = await fetchExternal('https://slow.example.com/api/data', { timeout: 10 })
		expect(result.status).toBe(false)
		expect(result.message).toBe('Request timed out')
	})

	it('handles HTTP errors', async () => {
		server.use(
			http.get('https://fail.example.com/api/data', () =>
				new HttpResponse(null, { status: 500, statusText: 'Server Error' })
			)
		)

		const result = await fetchExternal('https://fail.example.com/api/data')
		expect(result.status).toBe(false)
		expect(result.message).toContain('500')
	})

	it('returns text when responseType is text', async () => {
		server.use(
			http.get('https://text.example.com/data.txt', () =>
				new HttpResponse('plain text content')
			)
		)

		const result = await fetchExternal('https://text.example.com/data.txt', { responseType: 'text' })
		expect(result.status).toBe(true)
		expect(result.data).toBe('plain text content')
	})
})

describe('CSRF token lifecycle', () => {
	it('fetches and caches CSRF token', async () => {
		createStore()

		server.use(
			http.get('/api/csrf-token', () =>
				HttpResponse.json({ status: true, data: { csrf_token: 'cached-token' } })
			)
		)

		const token = await refreshCsrfToken()
		expect(token).toBe('cached-token')
	})

	it('handles CSRF 401 gracefully', async () => {
		const store = createStore()

		server.use(
			http.get('/api/csrf-token', () =>
				new HttpResponse(null, { status: 401 })
			)
		)

		const token = await refreshCsrfToken()
		expect(token).toBeNull()
		expect(store.sessionExpired).toBe(true)
	})

	it('clearCsrfToken resets and allows re-fetch', async () => {
		createStore()

		server.use(
			http.get('/api/csrf-token', () =>
				HttpResponse.json({ status: true, data: { csrf_token: 'token-1' } })
			)
		)

		const token1 = await refreshCsrfToken()
		expect(token1).toBe('token-1')

		clearCsrfToken()
		server.resetHandlers()

		server.use(
			http.get('/api/csrf-token', () =>
				HttpResponse.json({ status: true, data: { csrf_token: 'token-2' } })
			)
		)

		const token2 = await refreshCsrfToken()
		expect(token2).toBe('token-2')
	})
})
