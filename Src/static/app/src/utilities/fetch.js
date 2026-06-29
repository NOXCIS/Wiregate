import router from "@/router/router.js";
import {DashboardConfigurationStore} from "@/stores/DashboardConfigurationStore.js";

// CSRF token cache
let csrfToken = null;
let csrfTokenPromise = null;

export const getUrl = (url) => {
	const store = DashboardConfigurationStore();
	const apiKey = store.getActiveCrossServer();
	if (apiKey){
		return `${apiKey.host}${url}`
	}
	
	return import.meta.env.MODE === 'development' ? url 
		: `${window.location.protocol}//${(window.location.host + window.location.pathname + url).replace(/\/\//g, '/')}`
}

// Fetch CSRF token from server
const fetchCsrfToken = async () => {
	// Check if session is expired - don't try to fetch if we know we're not authenticated
	const store = DashboardConfigurationStore();
	if (store.sessionExpired) {
		csrfToken = null;
		return null;
	}
	
	if (csrfTokenPromise) {
		return csrfTokenPromise;
	}
	
	csrfTokenPromise = fetch(`${getUrl('/api/csrf-token')}`, {
		headers: {
			"content-type": "application/json"
		},
		credentials: 'include'
	})
	.then(response => {
		// Handle 401 (Unauthorized) gracefully - user not authenticated yet
		if (response.status === 401) {
			csrfToken = null;
			// Mark session as expired if we get 401
			const store = DashboardConfigurationStore();
			store.handleSessionExpiration();
			return null;
		}
		if (response.ok) {
			return response.json();
		}
		throw new Error(`Failed to fetch CSRF token: ${response.status}`);
	})
	.then(data => {
		if (data && data.status && data.data && data.data.csrf_token) {
			csrfToken = data.data.csrf_token;
			return csrfToken;
		}
		// Invalid response but not an error - user might not be authenticated
		csrfToken = null;
		return null;
	})
	.catch(error => {
		// Only log non-401 errors as warnings
		if (error.message && !error.message.includes('401')) {
			console.warn('CSRF token fetch failed:', error);
		}
		csrfToken = null;
		return null;
	})
	.finally(() => {
		csrfTokenPromise = null;
	});
	
	return csrfTokenPromise;
};

// Export function to clear CSRF token (e.g., on logout)
export const clearCsrfToken = () => {
	csrfToken = null;
	csrfTokenPromise = null;
};

// Export function to refresh CSRF token
export const refreshCsrfToken = async () => {
	csrfToken = null;
	csrfTokenPromise = null;
	return await fetchCsrfToken();
};

const getHeaders = (method = 'GET', {multipart = false} = {}) => {
	let headers = {}
	// For multipart/form-data uploads the browser must set the Content-Type
	// (including the multipart boundary) itself, so we only declare JSON here.
	if (!multipart) {
		headers["content-type"] = "application/json"
	}
	const store = DashboardConfigurationStore();
	const apiKey = store.getActiveCrossServer();
	if (apiKey){
		headers['wg-dashboard-apikey'] = apiKey.apiKey
	}
	
	// Add CSRF token for state-changing methods (when available)
	if (method !== 'GET' && csrfToken) {
		headers['X-CSRF-Token'] = csrfToken;
	}
	
	return headers
}

export const fetchGet = async (url, params=undefined, callback=undefined) => {
	const store = DashboardConfigurationStore();
	
	// Allow authenticate and validateAuthentication even if session expired.
	// Use startsWith to avoid substring matching (e.g. /api/authenticateBackdoor).
	const exemptUrls = ['/api/authenticate', '/api/validateAuthentication'];
	const isExempt = exemptUrls.some(exemptUrl => url === exemptUrl || url.startsWith(exemptUrl + '?'));
	
	// Prevent API calls if session expired (except exempt URLs)
	if (store.sessionExpired && !isExempt) {
		console.warn('Session expired - blocking API call to:', url);
		const expired = { status: false, message: 'Session expired' };
		if (callback) {
			callback(expired);
		}
		return expired;
	}
	
	const urlSearchParams = new URLSearchParams(params);
	try {
		const response = await fetch(`${getUrl(url)}?${urlSearchParams.toString()}`, {
			headers: getHeaders('GET'),
			credentials: 'include'
		});
		
		const store = DashboardConfigurationStore();
		if (!response.ok){
			if (response.status !== 200){
				if (response.status === 401){
					// Stop all polling intervals IMMEDIATELY to prevent rate limit lockout
					store.handleSessionExpiration();
					store.newMessage("WGDashboard", "Sign in session ended, please sign in again", "warning")
					// Redirect immediately - don't wait for callback
					router.push({path: '/signin'})
					const expired = { status: false, message: 'Session expired' };
					if (callback) {
						callback(expired);
					}
					return expired; // Exit early to prevent further processing
				} else if (response.status === 429) {
					// Redirect to 429 page for rate limiting
					// Only get retry_after time, don't disclose other limit details
					response.json().then(data => {
						if (data && data.data && data.data.retry_after) {
							const params = new URLSearchParams({
								retry_after: data.data.retry_after
							})
							router.push({path: `/429?${params.toString()}`})
						} else {
							router.push({path: '/429'})
						}
					}).catch(() => {
						router.push({path: '/429'})
					})
					const limited = { status: false, message: 'Rate limit exceeded' };
					if (callback) {
						callback(limited);
					}
					return limited;
				} else {
					throw new Error(response.statusText)
				}
			}
		} else {
			const data = await response.json();
			// Check response body for session expiration (validateAuthentication returns status: false)
			if (data && !data.status && url.includes('/api/validateAuthentication')) {
				const store = DashboardConfigurationStore();
				store.handleSessionExpiration();
			}
			if (callback) {
				callback(data);
			}
			return data;
		}
	} catch (x) {
		// Only redirect to signin if it's not a 429 error (already handled above)
		if (x.message && !x.message.includes('429')) {
			router.push({path: '/signin'})
		}
		const failed = { status: false, message: x.message || 'Request failed' };
		if (callback) {
			callback(failed);
		}
		return failed;
	}
}

// Download a binary/blob response (e.g. configuration backup archives) through
// the same session/credential handling as the JSON helpers. Returns the Fetch
// Response on success so the caller can read .blob(); returns null when the
// session is expired or a 401 redirect was triggered. GET requests do not
// require a CSRF token.
export const fetchDownload = async (url, params = undefined) => {
	const store = DashboardConfigurationStore();
	if (store.sessionExpired) {
		console.warn('Session expired - blocking download to:', url);
		return null;
	}

	const urlSearchParams = new URLSearchParams(params);
	const query = urlSearchParams.toString();
	const response = await fetch(`${getUrl(url)}${query ? `?${query}` : ''}`, {
		headers: getHeaders('GET'),
		credentials: 'include'
	});

	if (response.status === 401) {
		store.handleSessionExpiration();
		store.newMessage("WGDashboard", "Sign in session ended, please sign in again", "warning");
		router.push({ path: '/signin' });
		return null;
	}
	if (response.status === 429) {
		router.push({ path: '/429' });
		return null;
	}
	if (!response.ok) {
		throw new Error(response.statusText || `Request failed: ${response.status}`);
	}
	return response;
}

// Shared core for state-changing requests (POST/PUT/DELETE and multipart
// uploads). Handles session-expiry gating, CSRF token acquisition + one-shot
// retry on a CSRF 403, and 401/429 redirects. `payload` is either {body} for a
// JSON request or {formData} for a multipart upload.
const sendWithBody = async (method, url, payload, callback) => {
	const store = DashboardConfigurationStore();

	// Allow authenticate and validate-csrf even if session expired (no CSRF needed for these).
	// handshake removed — the backend only exposes it as GET, which never needs CSRF.
	const exemptPaths = ['/api/authenticate', '/api/validate-csrf'];
	const isExempt = exemptPaths.some(path => url === path || url.startsWith(path + '?'));

	// Prevent API calls if session expired (except exempt URLs)
	if (store.sessionExpired && !isExempt) {
		console.warn('Session expired - blocking API call to:', url);
		const expired = { status: false, message: 'Session expired' };
		if (callback) {
			callback(expired);
		}
		return expired;
	}

	const multipart = payload && payload.formData !== undefined;
	const buildRequest = () => ({
		headers: getHeaders(method, { multipart }),
		method,
		body: multipart ? payload.formData : JSON.stringify(payload.body),
		credentials: 'include'
	});

	// Fetch CSRF token for authenticated requests (except exempt endpoints)
	const needsCsrf = !isExempt;

	// Ensure we have a CSRF token before making the request.
	// Only fetch if we're not in a session-expired state
	if (needsCsrf && !csrfToken && !store.sessionExpired) {
		await fetchCsrfToken();
	}

	// Make the request
	let response = await fetch(`${getUrl(url)}`, buildRequest());

	// Handle CSRF token errors - retry once with fresh token
	if (response.status === 403) {
		try {
			const errorData = await response.clone().json();
			if (errorData.message && (errorData.message.includes('CSRF') || errorData.message.includes('csrf') ||
			    errorData.error && (errorData.error.includes('CSRF') || errorData.error.includes('csrf')))) {
				// CSRF token invalid or missing - try refreshing token once
				console.warn('CSRF token error, refreshing token and retrying...');
				csrfToken = null;
				const newToken = await fetchCsrfToken();

				if (newToken) {
					// Retry the request with new token
					response = await fetch(`${getUrl(url)}`, buildRequest());

					// If retry still fails, show message
					if (response.status === 403) {
						store.newMessage("Security", "Session token expired, please refresh the page", "warning");
					}
				} else {
					store.newMessage("Security", "Session token expired, please refresh the page", "warning");
				}
			}
		} catch (e) {
			// Couldn't parse error response, continue with original response
			console.warn('Could not parse CSRF error response:', e);
		}
	}

	// Handle the response
	try {
		if (!response.ok) {
			if (response.status !== 200) {
				if (response.status === 401) {
					// Stop all polling intervals IMMEDIATELY to prevent rate limit lockout
					const store = DashboardConfigurationStore();
					store.handleSessionExpiration();
					store.newMessage("WGDashboard", "Sign in session ended, please sign in again", "warning");
					router.push({path: '/signin'});
					return; // Exit early to prevent further processing
				} else if (response.status === 429) {
					// Redirect to 429 page for rate limiting
					try {
						const data = await response.json();
						if (data && data.data && data.data.retry_after) {
							const params = new URLSearchParams({
								retry_after: data.data.retry_after
							});
							router.push({path: `/429?${params.toString()}`});
						} else {
							router.push({path: '/429'});
						}
					} catch (e) {
						router.push({path: '/429'});
					}
					return;
				} else {
					throw new Error(response.statusText);
				}
			}
		}

		const data = await response.json();
		if (callback) {
			callback(data);
		}
		return data;
	} catch (x) {
		// Only redirect to signin if it's not a 429 error (already handled above)
		if (x.message && !x.message.includes('429')) {
			router.push({path: '/signin'});
		}
	}
}

export const fetchPost = async (url, body, callback) => {
	return sendWithBody('POST', url, { body }, callback);
}

export const fetchPut = async (url, body, callback) => {
	return sendWithBody('PUT', url, { body }, callback);
}

export const fetchDelete = async (url, body, callback) => {
	return sendWithBody('DELETE', url, { body }, callback);
}

// Upload one or more files via multipart/form-data. The caller builds and
// passes a FormData instance; CSRF + session handling match fetchPost.
export const fetchUpload = async (url, formData, callback) => {
	return sendWithBody('POST', url, { formData }, callback);
}

// Lightweight fetch for external / cross-origin URLs that don't go through
// the WireGate API proxy. No CSRF, no session handling, no store dependency.
// Options: { method, headers, body, timeout (ms), responseType ('json'|'text') }
// Returns { status: boolean, data?: any, message?: string }
export const fetchExternal = async (url, options = {}) => {
	const {
		method = 'GET',
		headers = {},
		body = null,
		timeout = 10000,
		responseType = 'json'
	} = options;

	const controller = new AbortController();
	const timeoutId = setTimeout(() => controller.abort(), timeout);

	try {
		const fetchOptions = {
			method,
			headers: {
				'content-type': 'application/json',
				...headers
			},
			signal: controller.signal
		};

		if (body && method !== 'GET') {
			fetchOptions.body = typeof body === 'string' ? body : JSON.stringify(body);
		}

		const response = await fetch(url, fetchOptions);

		if (!response.ok) {
			throw new Error(`HTTP ${response.status}: ${response.statusText}`);
		}

		const data = responseType === 'text' ? await response.text() : await response.json();
		return { status: true, data };
	} catch (error) {
		if (error.name === 'AbortError') {
			return { status: false, message: 'Request timed out' };
		}
		return { status: false, message: error.message };
	} finally {
		clearTimeout(timeoutId);
	}
}
