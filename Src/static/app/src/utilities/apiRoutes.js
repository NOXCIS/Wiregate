// Central map of dashboard API routes.
//
// Single source of truth for every "/api/..." path the frontend calls, so the
// endpoint strings are defined once instead of being scattered as literals
// across ~60 components. Static endpoints are string constants; endpoints that
// embed a path parameter are functions that take the parameter and return the
// path.
//
// Keep this in sync with the FastAPI routers under Src/wiregate/routes/.
// Intentionally NOT centralised here (and left as literals at their call site):
//   - /api/csrf-token, /api/authenticate, /api/validate-csrf, /api/handshake,
//     /api/validateAuthentication  -> referenced inside utilities/fetch.js and
//     the auth/exempt flows where the literal is part of the guard logic.
//   - /api/locale (utilities-free bootstrap in main.js, before Pinia exists).
//   - /api/ws/dashboard (websocket URL assembled in utilities/websocket.js).
//   - cross-host /api/handshake + /api/authenticate in RemoteServer.vue.

export const API = {
	// --- Auth / session ---
	authenticate: "/api/authenticate",
	validateAuthentication: "/api/validateAuthentication",
	signout: "/api/signout",
	resetMFA: "/api/Reset_MFA",

	// --- First-run setup wizard ---
	welcomeGetTotpLink: "/api/Welcome_GetTotpLink",
	welcomeVerifyTotpLink: "/api/Welcome_VerifyTotpLink",
	welcomeFinish: "/api/Welcome_Finish",

	// --- Dashboard configuration / theme / locale ---
	getDashboardConfiguration: "/api/getDashboardConfiguration",
	updateDashboardConfigurationItem: "/api/updateDashboardConfigurationItem",
	getDashboardTheme: "/api/getDashboardTheme",
	getDashboardUpdate: "/api/getDashboardUpdate",
	getCurrentVersionChangelog: "/api/getCurrentVersionChangelog",
	localeAvailable: "/api/locale/available",
	localeUpdate: "/api/locale/update",

	// --- API keys ---
	getDashboardAPIKeys: "/api/getDashboardAPIKeys",
	newDashboardAPIKey: "/api/newDashboardAPIKey",
	deleteDashboardAPIKey: "/api/deleteDashboardAPIKey",

	// --- LDAP ---
	getLDAPSettings: "/api/getLDAPSettings",
	testLDAPConnection: "/api/testLDAPConnection",
	saveLDAPSettings: "/api/saveLDAPSettings",

	// --- Email ---
	emailReady: "/api/email/ready",
	emailSend: "/api/email/send",
	emailPreviewBody: "/api/email/previewBody",

	// --- WireGuard configurations ---
	getConfigurations: "/api/getConfigurations",
	configStatusStream: "/api/config-status-stream",
	getWireguardConfigurationInfo: "/api/getWireguardConfigurationInfo",
	getConfigurationRealtimeTraffic: "/api/getConfigurationRealtimeTraffic",
	addConfiguration: "/api/addConfiguration",
	deleteConfiguration: "/api/deleteConfiguration",
	renameConfiguration: "/api/renameConfiguration",
	updateConfiguration: "/api/updateConfiguration",
	toggleConfiguration: "/api/toggleConfiguration/",
	getConfigurationRawFile: "/api/getConfigurationRawFile",
	updateConfigurationRawFile: "/api/updateConfigurationRawFile",
	getConfigTables: (type) => `/api/getConfigTables${type}`,
	updateConfigTables: (type) => `/api/updateConfigTables${type}`,

	// --- Peers ---
	getPeerSettings: "/api/get_peer_settings",
	getPeerRateLimit: "/api/get_peer_rate_limit",
	setPeerRateLimit: "/api/set_peer_rate_limit",
	removePeerRateLimit: "/api/remove_peer_rate_limit",
	getInterfaceScheduler: "/api/get_interface_scheduler",
	getAvailableIPs: (id) => `/api/getAvailableIPs/${id}`,
	addPeers: (id) => `/api/addPeers/${id}`,
	deletePeers: (id) => `/api/deletePeers/${id}`,
	restrictPeers: (id) => `/api/restrictPeers/${id}`,
	allowAccessPeers: (id) => `/api/allowAccessPeers/${id}`,
	updatePeerSettings: (id) => `/api/updatePeerSettings/${id}`,
	resetPeerData: (id) => `/api/resetPeerData/${id}`,
	downloadPeer: (id) => `/api/downloadPeer/${id}`,
	downloadAllPeers: (name) => `/api/downloadAllPeers/${name}`,
	cpsPatterns: (protocol) => `/api/cps-patterns/${protocol}`,

	// --- Peer schedule jobs ---
	savePeerScheduleJob: "/api/savePeerScheduleJob/",
	deletePeerScheduleJob: "/api/deletePeerScheduleJob/",
	getPeerScheduleJobLogs: (name) => `/api/getPeerScheduleJobLogs/${name}`,

	// --- Peer share links ---
	sharePeerGet: "/api/sharePeer/get",
	sharePeerCreate: "/api/sharePeer/create",
	sharePeerUpdate: "/api/sharePeer/update",

	// --- Configuration backups ---
	getConfigurationBackup: "/api/getConfigurationBackup",
	createConfigurationBackup: "/api/createConfigurationBackup",
	deleteConfigurationBackup: "/api/deleteConfigurationBackup",
	restoreConfigurationBackup: "/api/restoreConfigurationBackup",
	downloadConfigurationBackup: "/api/downloadConfigurationBackup",
	uploadConfigurationBackup: "/api/uploadConfigurationBackup",
	getAllConfigurationBackup: "/api/getAllConfigurationBackup",

	// --- Mesh network ---
	meshConfigurations: "/api/mesh/configurations",
	meshCreate: "/api/mesh/create",
	meshUpload: "/api/mesh/upload",
	meshUploadFor: (id) => `/api/mesh/${id}/upload`,
	meshConnectionsBulk: (id) => `/api/mesh/${id}/connections/bulk`,
	meshPreview: (id) => `/api/mesh/${id}/preview`,
	meshApply: (id) => `/api/mesh/${id}/apply`,

	// --- wg-tcp-tunnel (TLS pipe) ---
	wgtcptunnelStatus: "/api/wgtcptunnel/status",
	wgtcptunnelRoutes: "/api/wgtcptunnel/routes",
	wgtcptunnelEnable: (name) => `/api/wgtcptunnel/enable/${name}`,
	wgtcptunnelDisable: (name) => `/api/wgtcptunnel/disable/${name}`,

	// --- Cloudflare Zero Trust tunnel ---
	cloudflareTunnelStatus: "/api/cloudflare/tunnel/status",
	cloudflareTunnelEnable: (name) => `/api/cloudflare/tunnel/enable/${name}`,
	cloudflareTunnelDisable: (name) => `/api/cloudflare/tunnel/disable/${name}`,
	cloudflareSettings: "/api/cloudflare/settings",
	cloudflareVerify: "/api/cloudflare/verify",

	// --- Tor ---
	torConfig: "/api/tor/config",
	torConfigUpdate: "/api/tor/config/update",
	torProcessStatus: "/api/tor/process/status",
	torProcessControl: "/api/tor/process/control",
	torPluginUpdate: "/api/tor/plugin/update",
	torBridgesRefresh: "/api/tor/bridges/refresh",
	torLogsFiles: "/api/tor/logs/files",
	torLogs: "/api/tor/logs",
	torLogsClear: "/api/tor/logs/clear",

	// --- Database settings ---
	databaseConfig: "/api/database/config",
	databaseStats: "/api/database/stats",
	databaseTest: "/api/database/test",
	databaseClearCache: "/api/database/clear-cache",

	// --- Diagnostics ---
	systemStatus: "/api/systemStatus",
	pingGetAllPeersIpAddress: "/api/ping/getAllPeersIpAddress",
	pingExecute: "/api/ping/execute",
	tracerouteExecute: "/api/traceroute/execute",
};
