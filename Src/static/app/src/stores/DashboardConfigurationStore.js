import {defineStore} from "pinia";
import {fetchGet, fetchPost, clearCsrfToken} from "@/utilities/fetch.js";
import {API} from "@/utilities/apiRoutes.js";
import {v4} from "uuid";
import {GetLocale} from "@/utilities/locale.js";
import {wsManager} from "@/utilities/websocket.js";

// Guard to prevent multiple $subscribe registrations for CrossServer persistence
let _crossServerWatchRegistered = false;

const CROSS_SERVER_KEY = 'CrossServerConfiguration';
const ACTIVE_SERVER_KEY = 'ActiveCrossServerConfiguration';

export const DashboardConfigurationStore = defineStore('DashboardConfigurationStore', {
	state: () => {
		let crossServerConfig = { Enable: false, ServerList: {} };
		const storedConfig = window.localStorage.getItem(CROSS_SERVER_KEY);
		if (storedConfig !== null) {
			try {
				crossServerConfig = JSON.parse(storedConfig);
			} catch (e) {
				// Keep default on parse error
			}
		}

		let activeServer = undefined;
		const storedActive = window.localStorage.getItem(ACTIVE_SERVER_KEY);
		if (storedActive !== null) {
			activeServer = storedActive;
		}

		return {
			Redirect: undefined,
			Configuration: undefined,
			Messages: [],
			Peers: {
				Selecting: false,
				RefreshInterval: undefined
			},
			CrossServerConfiguration: crossServerConfig,
			SystemStatus: undefined,
			ActiveServerConfiguration: activeServer,
			IsElectronApp: false,
			ShowNavBar: false,
			Locale: undefined,
			loading: {
				configuration: false,
				configurations: false,
				overall: false
			},
			// Global interval tracker to stop all polling on session expiration
			registeredIntervals: new Set(),
			// Flag to prevent API calls after session expiration
			sessionExpired: false,
			// WebSocket connection state
			webSocketState: 'disconnected'
		};
	},
	actions: {
		initCrossServerConfiguration(){
			if (_crossServerWatchRegistered) return;
			_crossServerWatchRegistered = true;

			this.$subscribe((_mutation, state) => {
				window.localStorage.setItem(CROSS_SERVER_KEY, JSON.stringify(state.CrossServerConfiguration));
				if (state.ActiveServerConfiguration !== undefined && state.ActiveServerConfiguration !== null) {
					window.localStorage.setItem(ACTIVE_SERVER_KEY, state.ActiveServerConfiguration);
				} else {
					window.localStorage.removeItem(ACTIVE_SERVER_KEY);
				}
			});
		},
		syncCrossServerConfiguration(){
			// Persistence is handled automatically by $subscribe registered in initCrossServerConfiguration().
			// Kept for backward API compatibility.
		},
		addCrossServerConfiguration(){
			this.CrossServerConfiguration.ServerList[v4().toString()] = {host: "", apiKey: "", active: false}
		},
		deleteCrossServerConfiguration(key){
			delete this.CrossServerConfiguration.ServerList[key];
		},
		getActiveCrossServer(){
			const key = this.ActiveServerConfiguration;
			if (key && this.CrossServerConfiguration.ServerList) {
				return this.CrossServerConfiguration.ServerList[key];
			}
			return undefined;
		},
		setActiveCrossServer(key){
			this.ActiveServerConfiguration = key;
		},
		removeActiveCrossServer(){
			this.ActiveServerConfiguration = undefined;
		},
		async getConfiguration(){
			this.loading.configuration = true;
			try {
				await fetchGet(API.getDashboardConfiguration, {}, (res) => {
					if (res.status) this.Configuration = res.data
				});
			} finally {
				this.loading.configuration = false;
			}
		},
		async signOut(){
			await fetchGet(API.signout, {}, () => {
				// Clear CSRF token on logout
				clearCsrfToken();
				// Stop all registered intervals
				this.stopAllIntervals();
				// Disconnect WebSocket
				wsManager.disconnect();
				this.removeActiveCrossServer();
				document.cookie = '';
				this.$router.go('/signin')
			});
		},
		// Register an interval so it can be stopped globally on session expiration
		registerInterval(intervalId) {
			if (intervalId) {
				this.registeredIntervals.add(intervalId);
			}
		},
		// Unregister an interval (e.g., when component unmounts)
		unregisterInterval(intervalId) {
			if (intervalId) {
				this.registeredIntervals.delete(intervalId);
			}
		},
		// Stop all registered intervals (called on session expiration)
		stopAllIntervals() {
			this.registeredIntervals.forEach(intervalId => {
				if (intervalId) {
					clearInterval(intervalId);
				}
			});
			this.registeredIntervals.clear();
			// Also clear intervals stored in other stores
			if (this.Peers.RefreshInterval) {
				clearInterval(this.Peers.RefreshInterval);
				this.Peers.RefreshInterval = undefined;
			}
			// Also clear intervals in WireguardConfigurationsStore
			// Use dynamic import to avoid circular dependency issues
			import("@/stores/WireguardConfigurationsStore.js").then(({ WireguardConfigurationsStore }) => {
				const wireguardStore = WireguardConfigurationsStore();
				if (wireguardStore.ConfigurationListInterval) {
					clearInterval(wireguardStore.ConfigurationListInterval);
					wireguardStore.ConfigurationListInterval = undefined;
				}
			}).catch(() => {
				// Ignore errors if store not available
			});
		},
		// Handle session expiration - stop intervals, disconnect WebSocket, and set flag
		handleSessionExpiration() {
			if (!this.sessionExpired) {
				this.sessionExpired = true;
				this.stopAllIntervals();
				// Disconnect WebSocket on session expiration
				wsManager.disconnect();
			}
		},
		// Reset session expired flag (called on successful login)
		resetSessionExpired() {
			this.sessionExpired = false;
			// Reset WebSocket manager and reconnect if there are pending subscriptions
			wsManager.reset();
		},
		// Initialize WebSocket state listener
		initWebSocketStateListener() {
			wsManager.onStateChange((state) => {
				this.webSocketState = state;
			});
		},
		// Get WebSocket manager for direct access
		getWebSocketManager() {
			return wsManager;
		},
		newMessage(from, content, type){
			this.Messages.push({
				id: v4(),
				from: GetLocale(from),
				content: GetLocale(content),
				type: type,
				show: true
			})
		},
		applyLocale(key){
			if (this.Locale === null) 
				return key
			const reg = Object.keys(this.Locale)
			const match = reg.filter(x => {
				return key.match(new RegExp('^' + x + '$', 'g')) !== null
			})
			if (match.length === 0 || match.length > 1){
				return key
			}
			return this.Locale[match[0]]
		}
	}
});