/**
 * Global test setup for Vitest + Wiregate frontend tests.
 *
 * - Starts MSW server to intercept all fetch() calls at the network level.
 * - Resets handlers between tests so each test gets a clean slate.
 * - Provides a mock router that tests can inspect for navigation calls.
 * - Sets import.meta.env.MODE to 'development' by default (tests can override).
 */
import { setupServer } from 'msw/node'
import { defaultHandlers } from './mocks/handlers.js'
import { afterAll, afterEach, beforeAll, beforeEach, vi } from 'vitest'

// --- MSW Server ---
export const server = setupServer(...defaultHandlers)

beforeAll(() => server.listen({ onUnhandledRequest: 'warn' }))
afterEach(() => server.resetHandlers())
afterAll(() => server.close())

// --- Mock Vue Router ---
// Components that import router directly will get this mock.
// Tests can import { mockRouter } to inspect push/replace/go calls.
export const mockRouter = {
	push: vi.fn(),
	replace: vi.fn(),
	go: vi.fn(),
	currentRoute: { value: { path: '/', meta: {} } }
}

vi.mock('@/router/router.js', () => ({
	default: mockRouter
}))

// --- Mock import.meta.env.MODE ---
// fetch.js uses import.meta.env.MODE to decide URL construction.
// Default to 'development' since tests run in that context.
vi.stubEnv('MODE', 'development')

// --- Ensure localStorage is clean before each test ---
beforeEach(() => {
	window.localStorage.clear()
	mockRouter.push.mockClear()
	mockRouter.replace.mockClear()
	mockRouter.go.mockClear()
})
