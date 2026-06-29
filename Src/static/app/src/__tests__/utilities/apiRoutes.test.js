/**
 * Tests for utilities/apiRoutes.js
 *
 * Verifies that every API endpoint is correctly defined — static strings
 * are strings, parameterized functions return the expected path.
 */
import { describe, expect, it } from 'vitest'
import { API } from '@/utilities/apiRoutes.js'

describe('API route map', () => {
	// --- Auth / session ---
	it('has auth endpoints', () => {
		expect(API.authenticate).toBe('/api/authenticate')
		expect(API.validateAuthentication).toBe('/api/validateAuthentication')
		expect(API.signout).toBe('/api/signout')
		expect(API.resetMFA).toBe('/api/Reset_MFA')
	})

	// --- Setup wizard ---
	it('has welcome/setup endpoints', () => {
		expect(API.welcomeGetTotpLink).toBe('/api/Welcome_GetTotpLink')
		expect(API.welcomeVerifyTotpLink).toBe('/api/Welcome_VerifyTotpLink')
		expect(API.welcomeFinish).toBe('/api/Welcome_Finish')
	})

	// --- Dashboard configuration ---
	it('has dashboard configuration endpoints', () => {
		expect(API.getDashboardConfiguration).toBe('/api/getDashboardConfiguration')
		expect(API.updateDashboardConfigurationItem).toBe('/api/updateDashboardConfigurationItem')
		expect(API.getDashboardTheme).toBe('/api/getDashboardTheme')
		expect(API.getDashboardUpdate).toBe('/api/getDashboardUpdate')
		expect(API.getCurrentVersionChangelog).toBe('/api/getCurrentVersionChangelog')
		expect(API.localeAvailable).toBe('/api/locale/available')
		expect(API.localeUpdate).toBe('/api/locale/update')
	})

	// --- API keys ---
	it('has API key management endpoints', () => {
		expect(API.getDashboardAPIKeys).toBe('/api/getDashboardAPIKeys')
		expect(API.newDashboardAPIKey).toBe('/api/newDashboardAPIKey')
		expect(API.deleteDashboardAPIKey).toBe('/api/deleteDashboardAPIKey')
	})

	// --- LDAP ---
	it('has LDAP endpoints', () => {
		expect(API.getLDAPSettings).toBe('/api/getLDAPSettings')
		expect(API.testLDAPConnection).toBe('/api/testLDAPConnection')
		expect(API.saveLDAPSettings).toBe('/api/saveLDAPSettings')
	})

	// --- Email ---
	it('has email endpoints', () => {
		expect(API.emailReady).toBe('/api/email/ready')
		expect(API.emailSend).toBe('/api/email/send')
		expect(API.emailPreviewBody).toBe('/api/email/previewBody')
	})

	// --- WireGuard configurations ---
	it('has WireGuard configuration endpoints', () => {
		expect(API.getConfigurations).toBe('/api/getConfigurations')
		expect(API.configStatusStream).toBe('/api/config-status-stream')
		expect(API.getWireguardConfigurationInfo).toBe('/api/getWireguardConfigurationInfo')
		expect(API.getConfigurationRealtimeTraffic).toBe('/api/getConfigurationRealtimeTraffic')
		expect(API.addConfiguration).toBe('/api/addConfiguration')
		expect(API.deleteConfiguration).toBe('/api/deleteConfiguration')
		expect(API.renameConfiguration).toBe('/api/renameConfiguration')
		expect(API.updateConfiguration).toBe('/api/updateConfiguration')
		expect(API.toggleConfiguration).toBe('/api/toggleConfiguration/')
		expect(API.getConfigurationRawFile).toBe('/api/getConfigurationRawFile')
		expect(API.updateConfigurationRawFile).toBe('/api/updateConfigurationRawFile')
	})

	it('has parameterized config table endpoints', () => {
		expect(API.getConfigTables('NAT')).toBe('/api/getConfigTablesNAT')
		expect(API.getConfigTables('FILTER')).toBe('/api/getConfigTablesFILTER')
		expect(API.updateConfigTables('NAT')).toBe('/api/updateConfigTablesNAT')
	})

	// --- Peers ---
	it('has peer endpoints', () => {
		expect(API.getPeerSettings).toBe('/api/get_peer_settings')
		expect(API.getPeerRateLimit).toBe('/api/get_peer_rate_limit')
		expect(API.setPeerRateLimit).toBe('/api/set_peer_rate_limit')
		expect(API.removePeerRateLimit).toBe('/api/remove_peer_rate_limit')
		expect(API.getInterfaceScheduler).toBe('/api/get_interface_scheduler')
	})

	it('has parameterized peer endpoints', () => {
		expect(API.getAvailableIPs('wg0')).toBe('/api/getAvailableIPs/wg0')
		expect(API.addPeers('wg0')).toBe('/api/addPeers/wg0')
		expect(API.deletePeers('wg0')).toBe('/api/deletePeers/wg0')
		expect(API.restrictPeers('wg0')).toBe('/api/restrictPeers/wg0')
		expect(API.allowAccessPeers('wg0')).toBe('/api/allowAccessPeers/wg0')
		expect(API.updatePeerSettings('wg0')).toBe('/api/updatePeerSettings/wg0')
		expect(API.resetPeerData('wg0')).toBe('/api/resetPeerData/wg0')
		expect(API.downloadPeer('wg0')).toBe('/api/downloadPeer/wg0')
		expect(API.downloadAllPeers('myvpn')).toBe('/api/downloadAllPeers/myvpn')
	})

	it('has CPS patterns endpoint', () => {
		expect(API.cpsPatterns('awg')).toBe('/api/cps-patterns/awg')
		expect(API.cpsPatterns('wg')).toBe('/api/cps-patterns/wg')
	})

	// --- Schedule jobs ---
	it('has schedule job endpoints', () => {
		expect(API.savePeerScheduleJob).toBe('/api/savePeerScheduleJob/')
		expect(API.deletePeerScheduleJob).toBe('/api/deletePeerScheduleJob/')
		expect(API.getPeerScheduleJobLogs('wg0')).toBe('/api/getPeerScheduleJobLogs/wg0')
	})

	// --- Share links ---
	it('has share link endpoints', () => {
		expect(API.sharePeerGet).toBe('/api/sharePeer/get')
		expect(API.sharePeerCreate).toBe('/api/sharePeer/create')
		expect(API.sharePeerUpdate).toBe('/api/sharePeer/update')
	})

	// --- Backups ---
	it('has backup endpoints', () => {
		expect(API.getConfigurationBackup).toBe('/api/getConfigurationBackup')
		expect(API.createConfigurationBackup).toBe('/api/createConfigurationBackup')
		expect(API.deleteConfigurationBackup).toBe('/api/deleteConfigurationBackup')
		expect(API.restoreConfigurationBackup).toBe('/api/restoreConfigurationBackup')
		expect(API.downloadConfigurationBackup).toBe('/api/downloadConfigurationBackup')
		expect(API.uploadConfigurationBackup).toBe('/api/uploadConfigurationBackup')
		expect(API.getAllConfigurationBackup).toBe('/api/getAllConfigurationBackup')
	})

	// --- Mesh ---
	it('has mesh network endpoints', () => {
		expect(API.meshConfigurations).toBe('/api/mesh/configurations')
		expect(API.meshCreate).toBe('/api/mesh/create')
		expect(API.meshUpload).toBe('/api/mesh/upload')
	})

	it('has parameterized mesh endpoints', () => {
		expect(API.meshUploadFor('abc123')).toBe('/api/mesh/abc123/upload')
		expect(API.meshConnectionsBulk('abc123')).toBe('/api/mesh/abc123/connections/bulk')
		expect(API.meshPreview('abc123')).toBe('/api/mesh/abc123/preview')
		expect(API.meshApply('abc123')).toBe('/api/mesh/abc123/apply')
	})

	// --- TLS pipe ---
	it('has TLS pipe / TCP tunnel endpoints', () => {
		expect(API.wgtcptunnelStatus).toBe('/api/wgtcptunnel/status')
		expect(API.wgtcptunnelRoutes).toBe('/api/wgtcptunnel/routes')
		expect(API.wgtcptunnelEnable('tunnel1')).toBe('/api/wgtcptunnel/enable/tunnel1')
		expect(API.wgtcptunnelDisable('tunnel1')).toBe('/api/wgtcptunnel/disable/tunnel1')
	})

	// --- Tor ---
	it('has Tor endpoints', () => {
		expect(API.torConfig).toBe('/api/tor/config')
		expect(API.torConfigUpdate).toBe('/api/tor/config/update')
		expect(API.torProcessStatus).toBe('/api/tor/process/status')
		expect(API.torProcessControl).toBe('/api/tor/process/control')
		expect(API.torPluginUpdate).toBe('/api/tor/plugin/update')
		expect(API.torBridgesRefresh).toBe('/api/tor/bridges/refresh')
		expect(API.torLogsFiles).toBe('/api/tor/logs/files')
		expect(API.torLogs).toBe('/api/tor/logs')
		expect(API.torLogsClear).toBe('/api/tor/logs/clear')
	})

	// --- Database ---
	it('has database endpoints', () => {
		expect(API.databaseConfig).toBe('/api/database/config')
		expect(API.databaseStats).toBe('/api/database/stats')
		expect(API.databaseTest).toBe('/api/database/test')
		expect(API.databaseClearCache).toBe('/api/database/clear-cache')
	})

	// --- Diagnostics ---
	it('has diagnostics endpoints', () => {
		expect(API.systemStatus).toBe('/api/systemStatus')
		expect(API.pingGetAllPeersIpAddress).toBe('/api/ping/getAllPeersIpAddress')
		expect(API.pingExecute).toBe('/api/ping/execute')
		expect(API.tracerouteExecute).toBe('/api/traceroute/execute')
	})

	// --- Integrity ---
	it('has no undefined endpoints', () => {
		const keys = Object.keys(API)
		expect(keys.length).toBeGreaterThan(0)
		for (const key of keys) {
			expect(API[key], `API.${key} should be defined`).toBeDefined()
		}
	})

	it('all static endpoints are strings', () => {
		for (const [key, value] of Object.entries(API)) {
			if (typeof value === 'string') {
				expect(value, `API.${key} should start with /api/`).toMatch(/^\/api\//)
			}
		}
	})

	it('all parameterized endpoints are functions', () => {
		const functions = [
			'getConfigTables', 'updateConfigTables',
			'getAvailableIPs', 'addPeers', 'deletePeers', 'restrictPeers',
			'allowAccessPeers', 'updatePeerSettings', 'resetPeerData',
			'downloadPeer', 'downloadAllPeers', 'cpsPatterns',
			'getPeerScheduleJobLogs',
			'meshUploadFor', 'meshConnectionsBulk', 'meshPreview', 'meshApply',
			'wgtcptunnelEnable', 'wgtcptunnelDisable'
		]
		for (const fn of functions) {
			expect(typeof API[fn], `API.${fn} should be a function`).toBe('function')
		}
	})
})
