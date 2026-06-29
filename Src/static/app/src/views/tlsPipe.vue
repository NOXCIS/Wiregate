<script setup>
import { ref, computed, onMounted, onBeforeUnmount, watch } from 'vue'
import { fetchGet, fetchPost } from '@/utilities/fetch.js'
import { API } from '@/utilities/apiRoutes.js'
import { DashboardConfigurationStore } from '@/stores/DashboardConfigurationStore.js'
import { WireguardConfigurationsStore } from '@/stores/WireguardConfigurationsStore.js'
import LocaleText from '@/components/text/localeText.vue'

const dashboardStore = DashboardConfigurationStore()
const wireguardStore = WireguardConfigurationsStore()
const loading = ref(true)
const saving = ref(false)
const refreshInterval = ref(null)

// Server status
const serverStatus = ref({
	count: 0,
	route_count: 0,
	running_count: 0,
	servers: {}
})

// Routes (configs using TCP tunnel)
const routes = ref([])

// New config to add
const newConfig = ref({
	configName: '',
	tcp_port: 443,
	wireguard_port: 51820,
	max_connections: 100,
	max_queue_size: 1000,
	use_websocket: false,
	use_tls: false,
	use_standard_ssl: true,  // Use standard SSL locations by default
	tls_cert_path: '',
	tls_key_path: '',
	tls_ca_path: ''
})

// Standard SSL locations (matching backend SSLConfig.py)
const standardSSLLocations = [
	'/WireGate/SSL_CERT',
	'./SSL_CERT',
	'./configs/ssl',
	'/etc/ssl/wiregate'
]

// Watch for config selection to auto-populate WireGuard port
watch(() => newConfig.value.configName, (newConfigName) => {
	if (newConfigName) {
		const selectedConfig = wireguardStore.Configurations?.find(c => c.Name === newConfigName)
		if (selectedConfig?.ListenPort) {
			newConfig.value.wireguard_port = parseInt(selectedConfig.ListenPort) || 51820
		}
	}
})

// Available configs (not yet using TCP tunnel)
const availableConfigs = computed(() => {
	const usedConfigs = routes.value.map(r => r.config_name)
	return wireguardStore.Configurations?.filter(c => !usedConfigs.includes(c.Name)) || []
})

// Group routes by TCP port for visual grouping
const routesByPort = computed(() => {
	const grouped = new Map()
	routes.value.forEach(route => {
		const port = route.tcp_port
		if (!grouped.has(port)) {
			grouped.set(port, [])
		}
		grouped.get(port).push(route)
	})
	// Sort by TCP port and convert to array for template iteration
	return Array.from(grouped.entries()).sort((a, b) => a[0] - b[0])
})

// Helper function to normalize boolean values (handles 0/1, true/false, "0"/"1", "true"/"false", etc.)
const toBool = (value) => {
	if (value === null || value === undefined) return false
	if (typeof value === 'boolean') return value
	if (typeof value === 'number') return value !== 0
	if (typeof value === 'string') {
		const lower = value.toLowerCase().trim()
		return lower === 'true' || lower === '1' || lower === 'yes'
	}
	return Boolean(value)
}

// Helper function to get transport type for a route
const getTransportType = (route) => {
	if (!route) return 'tcp'
	const useTls = toBool(route.use_tls)
	const useWebsocket = toBool(route.use_websocket)
	
	if (useTls && useWebsocket) return 'wss'
	if (useTls) return 'tls'
	if (useWebsocket) return 'ws'
	return 'tcp'
}

// Helper function to get the most secure transport type from a group of routes
const getMostSecureTransportType = (routes) => {
	if (!routes || routes.length === 0) return 'tcp'
	
	// Check all routes and find the most secure transport
	// Priority: WSS > TLS > WS > TCP
	let hasWss = false
	let hasTls = false
	let hasWs = false
	
	for (const route of routes) {
		const transportType = getTransportType(route)
		if (transportType === 'wss') hasWss = true
		else if (transportType === 'tls') hasTls = true
		else if (transportType === 'ws') hasWs = true
	}
	
	if (hasWss) return 'wss'
	if (hasTls) return 'tls'
	if (hasWs) return 'ws'
	return 'tcp'
}

// Fetch server status
const fetchStatus = async () => {
	// Save current scroll position before updating
	const main = document.querySelector("main")
	const scrollPosition = main ? main.scrollTop : 0
	
	await fetchGet(API.wgtcptunnelStatus, {}, (res) => {
		if (res.status && res.data) {
			serverStatus.value = {
				count: res.data.count || 0,
				route_count: res.data.route_count || 0,
				running_count: res.data.running_count || 0,
				servers: res.data.servers || {}
			}
			// Restore scroll position after update (next tick to ensure DOM is updated)
			if (main) {
				setTimeout(() => {
					main.scrollTop = scrollPosition
				}, 0)
			}
		}
	})
}

// Fetch all routes with details
const fetchRoutes = async () => {
	// Save current scroll position before updating
	const main = document.querySelector("main")
	const scrollPosition = main ? main.scrollTop : 0
	
	await fetchGet(API.wgtcptunnelRoutes, {}, (res) => {
		if (res.status && res.data) {
			routes.value = res.data
			// Restore scroll position after update (next tick to ensure DOM is updated)
			if (main) {
				setTimeout(() => {
					main.scrollTop = scrollPosition
				}, 0)
			}
		}
	})
}

// Load all data
const loadData = async (isInitialLoad = false) => {
	// Only show loading spinner on initial load, not on background refreshes
	if (isInitialLoad) {
		loading.value = true
	}
	await Promise.all([fetchStatus(), fetchRoutes()])
	if (isInitialLoad) {
		loading.value = false
	}
}

// Enable TCP route for a config
const enableRoute = async () => {
	if (!newConfig.value.configName) {
		dashboardStore.newMessage('TCP Route', 'Please select a configuration', 'warning')
		return
	}
	if (!newConfig.value.tcp_port || newConfig.value.tcp_port < 1 || newConfig.value.tcp_port > 65535) {
		dashboardStore.newMessage('TCP Route', 'Please enter a valid TCP port (1-65535)', 'danger')
		return
	}
	
	saving.value = true
	await fetchPost(API.wgtcptunnelEnable(newConfig.value.configName), {
		tcp_port: newConfig.value.tcp_port,
		wireguard_port: newConfig.value.wireguard_port,
		max_connections: newConfig.value.max_connections,
		max_queue_size: newConfig.value.max_queue_size,
		use_websocket: newConfig.value.use_websocket,
		use_tls: newConfig.value.use_tls,
		tls_cert_path: newConfig.value.use_standard_ssl ? null : (newConfig.value.tls_cert_path || null),
		tls_key_path: newConfig.value.use_standard_ssl ? null : (newConfig.value.tls_key_path || null),
		tls_ca_path: newConfig.value.tls_ca_path || null
	}, (res) => {
		if (res.status) {
			dashboardStore.newMessage('TCP Route', `Route added for ${newConfig.value.configName}`, 'success')
			// Reset form
			newConfig.value = {
				configName: '',
				tcp_port: 443,
				wireguard_port: 51820,
				max_connections: 100,
				max_queue_size: 1000,
				use_websocket: false,
				use_tls: false,
				use_standard_ssl: true,
				tls_cert_path: '',
				tls_key_path: '',
				tls_ca_path: ''
			}
			loadData(false)
		} else {
			dashboardStore.newMessage('TCP Route', res.message || 'Failed to add route', 'danger')
		}
		saving.value = false
	})
}

// Disable TCP route for a config
const disableRoute = async (configName) => {
	if (!confirm(`Remove TCP route for ${configName}?`)) return
	
	saving.value = true
	await fetchPost(API.wgtcptunnelDisable(configName), {}, (res) => {
		if (res.status) {
			dashboardStore.newMessage('TCP Route', `Route removed for ${configName}`, 'success')
			loadData(false)
		} else {
			dashboardStore.newMessage('TCP Route', res.message || 'Failed to remove route', 'danger')
		}
		saving.value = false
	})
}

// Initialize
onMounted(async () => {
	// Load configurations first so the dropdown is populated
	await wireguardStore.getConfigurations()
	
	// Then load TCP tunnel data (initial load with loading spinner)
	await loadData(true)
	
	// Set up refresh interval (background refresh without loading spinner)
	refreshInterval.value = setInterval(() => loadData(false), 10000)
	dashboardStore.registerInterval(refreshInterval.value)
})

onBeforeUnmount(() => {
	if (refreshInterval.value) {
		dashboardStore.unregisterInterval(refreshInterval.value)
		clearInterval(refreshInterval.value)
	}
})
</script>

<template>
<div class="mt-md-5 mt-3 text-body">
	<div class="container-fluid px-lg-4">
		<!-- Header -->
		<h3 class="mb-3 text-body">
			<LocaleText t="TCP Tunnel Server"></LocaleText>
		</h3>

	<!-- Loading State -->
	<div v-if="loading" class="text-center py-5">
		<div class="spinner-border text-primary" role="status">
			<span class="visually-hidden">Loading...</span>
		</div>
	</div>

	<template v-else>
		<!-- Server Status Card -->
		<div class="row g-4 mb-4">
			<div class="col-12 col-lg-8">
				<div class="card border-0 shadow-sm rounded-4">
					<div class="card-body p-4">
						<div class="d-flex align-items-center justify-content-between mb-4">
							<h5 class="mb-0 d-flex align-items-center gap-2">
								<i class="bi bi-hdd-network-fill"></i>
								<LocaleText t="Server Status"></LocaleText>
							</h5>
							<div class="d-flex align-items-center gap-2">
								<span v-if="serverStatus.running_count > 0" 
								      class="badge bg-success d-flex align-items-center gap-2 px-3 py-2">
									<span class="pulse-dot bg-white"></span>
									{{ serverStatus.running_count }} <LocaleText t="Running"></LocaleText>
								</span>
								<span v-else class="badge bg-secondary px-3 py-2">
									<LocaleText t="No Active Tunnels"></LocaleText>
								</span>
								<button class="btn btn-sm btn-outline-secondary" @click="() => loadData(false)" :disabled="loading">
									<i class="bi bi-arrow-clockwise"></i>
								</button>
							</div>
						</div>
						
						<div class="row g-4">
							<div class="col-6 col-md-4">
								<div class="p-3 bg-body-tertiary rounded-3 text-center">
									<div class="text-muted small mb-1">
										<LocaleText t="Configured Routes"></LocaleText>
									</div>
									<div class="h4 mb-0 font-monospace text-primary">
										{{ serverStatus.route_count }}
									</div>
								</div>
							</div>
							<div class="col-6 col-md-4">
								<div class="p-3 bg-body-tertiary rounded-3 text-center">
									<div class="text-muted small mb-1">
										<LocaleText t="Active Servers"></LocaleText>
									</div>
									<div class="h4 mb-0 font-monospace text-success">
										{{ serverStatus.running_count }}
									</div>
								</div>
							</div>
							<div class="col-6 col-md-4">
								<div class="p-3 bg-body-tertiary rounded-3 text-center">
									<div class="text-muted small mb-1">
										<LocaleText t="Total Servers"></LocaleText>
									</div>
									<div class="h4 mb-0 font-monospace">
										{{ serverStatus.count }}
									</div>
								</div>
							</div>
						</div>
					</div>
				</div>
			</div>
			
			<!-- Info Card -->
			<div class="col-12 col-lg-4">
				<div class="card border-0 shadow-sm rounded-4 h-100 bg-body-tertiary">
					<div class="card-body p-4">
						<h6 class="mb-3 d-flex align-items-center gap-2">
							<i class="bi bi-info-circle-fill text-primary"></i>
							<LocaleText t="How It Works"></LocaleText>
						</h6>
						<p class="small text-muted mb-3">
							One tunnel server per TCP port. Multiple WireGuard configs can share the same port via routing.
						</p>
						<h6 class="small text-muted mb-2">Transport Options:</h6>
						<ul class="list-unstyled small mb-0">
							<li class="mb-2 d-flex align-items-start gap-2">
								<span class="badge bg-secondary-subtle text-secondary-emphasis" style="min-width: 45px;">TCP</span>
								<span class="text-muted">Raw TCP transport</span>
							</li>
							<li class="mb-2 d-flex align-items-start gap-2">
								<span class="badge bg-warning-subtle text-warning-emphasis" style="min-width: 45px;">TLS</span>
								<span class="text-muted">Encrypted TCP with TLS/SSL</span>
							</li>
							<li class="mb-2 d-flex align-items-start gap-2">
								<span class="badge bg-info-subtle text-info-emphasis" style="min-width: 45px;">WS</span>
								<span class="text-muted">WebSocket for proxy compatibility</span>
							</li>
							<li class="mb-2 d-flex align-items-start gap-2">
								<span class="badge bg-success-subtle text-success-emphasis" style="min-width: 45px;">WSS</span>
								<span class="text-muted">WebSocket over TLS (most secure)</span>
							</li>
						</ul>
					</div>
				</div>
			</div>
		</div>

		<!-- Routes Table - Grouped by TCP Port -->
		<div class="card border-0 shadow-sm rounded-4">
			<div class="card-header bg-transparent border-0 p-4 pb-3">
				<div class="d-flex align-items-center justify-content-between">
					<h5 class="mb-0 d-flex align-items-center gap-2">
						<i class="bi bi-signpost-split"></i>
						<LocaleText t="Configured Routes"></LocaleText>
						<span v-if="routes.length > 0" class="badge bg-primary-subtle text-primary-emphasis ms-2">
							{{ routes.length }} <LocaleText t="routes"></LocaleText>
						</span>
						<span v-if="routesByPort.length > 0" class="badge bg-secondary-subtle text-secondary-emphasis ms-1">
							{{ routesByPort.length }} <LocaleText t="servers"></LocaleText>
						</span>
					</h5>
					<button class="btn btn-sm btn-outline-secondary" 
					        @click="() => loadData(false)" 
					        :disabled="loading"
					        title="Refresh">
						<i class="bi bi-arrow-clockwise"></i>
					</button>
				</div>
			</div>
			<div class="card-body p-4">
				<!-- Routes List - Grouped by TCP Port -->
				<div v-if="routes.length > 0">
					<div v-for="[tcpPort, portRoutes] in routesByPort" :key="tcpPort" class="mb-4">
						<!-- TCP Port Group Header -->
						<div class="d-flex align-items-center gap-2 mb-2 pb-2 border-bottom">
							<i class="bi bi-hdd-stack text-primary"></i>
							<span class="fw-semibold">TCP Port</span>
							<code class="bg-primary-subtle text-primary-emphasis px-2 py-1 rounded fw-bold">{{ tcpPort }}</code>
							<!-- Transport Badge (uses most secure transport from all routes sharing this port) -->
							<template v-if="portRoutes && portRoutes.length > 0">
								<span v-if="getMostSecureTransportType(portRoutes) === 'wss'" 
								      class="badge bg-success-subtle text-success-emphasis"
								      title="WebSocket over TLS (most secure and compatible)">
									<i class="bi bi-shield-check me-1"></i>WSS
								</span>
								<span v-else-if="getMostSecureTransportType(portRoutes) === 'tls'" 
								      class="badge bg-warning-subtle text-warning-emphasis"
								      title="TLS/SSL encrypted">
									<i class="bi bi-shield-lock me-1"></i>TLS
								</span>
								<span v-else-if="getMostSecureTransportType(portRoutes) === 'ws'" 
								      class="badge bg-info-subtle text-info-emphasis"
								      title="WebSocket transport">
									<i class="bi bi-globe me-1"></i>WS
								</span>
								<span v-else 
								      class="badge bg-secondary-subtle text-secondary-emphasis"
								      title="Raw TCP transport">
									<i class="bi bi-ethernet me-1"></i>TCP
								</span>
							</template>
							<span v-if="portRoutes.length > 1" 
							      class="badge bg-primary-subtle text-primary-emphasis"
							      title="Multiple routes share this TCP port (routing mode enabled)">
								<i class="bi bi-diagram-2 me-1"></i>{{ portRoutes.length }} routes sharing
							</span>
							<span v-if="portRoutes[0]?.running" class="badge bg-success-subtle text-success-emphasis ms-auto">
								<i class="bi bi-check-circle me-1"></i>Server Running
							</span>
							<span v-else class="badge bg-secondary-subtle text-secondary-emphasis ms-auto">
								Server Stopped
							</span>
						</div>
						
						<!-- Routes Table for this Port -->
						<div class="table-responsive">
							<table class="table table-hover align-middle mb-0">
								<thead class="table-light">
									<tr>
										<th><LocaleText t="Configuration"></LocaleText></th>
										<th><LocaleText t="WireGuard Port"></LocaleText></th>
										<th><LocaleText t="Transport"></LocaleText></th>
										<th class="text-end"><LocaleText t="Actions"></LocaleText></th>
									</tr>
								</thead>
								<tbody>
									<tr v-for="route in portRoutes" :key="route.config_name">
										<td>
											<div class="d-flex align-items-center gap-2">
												<i class="bi bi-hdd-network text-muted"></i>
												<span class="fw-medium">{{ route.config_name }}</span>
											</div>
										</td>
										<td>
											<code class="bg-body-tertiary px-2 py-1 rounded">{{ route.wireguard_port }}</code>
										</td>
										<td>
											<span v-if="getTransportType(route) === 'wss'" 
											      class="badge bg-success-subtle text-success-emphasis"
											      title="WebSocket over TLS (most secure and compatible)">
												<i class="bi bi-shield-check me-1"></i>WSS
											</span>
											<span v-else-if="getTransportType(route) === 'tls'" 
											      class="badge bg-warning-subtle text-warning-emphasis"
											      title="TLS/SSL encrypted">
												<i class="bi bi-shield-lock me-1"></i>TLS
											</span>
											<span v-else-if="getTransportType(route) === 'ws'" 
											      class="badge bg-info-subtle text-info-emphasis"
											      title="WebSocket transport">
												<i class="bi bi-globe me-1"></i>WS
											</span>
											<span v-else 
											      class="badge bg-secondary-subtle text-secondary-emphasis"
											      title="Raw TCP transport">
												<i class="bi bi-ethernet me-1"></i>TCP
											</span>
										</td>
										<td class="text-end">
											<button class="btn btn-sm btn-outline-danger" 
											        @click="disableRoute(route.config_name)"
											        :disabled="saving"
											        title="Remove Route">
												<i class="bi bi-trash"></i>
											</button>
										</td>
									</tr>
								</tbody>
							</table>
						</div>
					</div>
				</div>
				
				<!-- Empty State -->
				<div v-else class="text-center py-5 text-muted">
					<i class="bi bi-signpost fs-1 mb-3 d-block opacity-50"></i>
					<p class="mb-0"><LocaleText t="No routes configured"></LocaleText></p>
					<p class="small"><LocaleText t="Add a route below to get started"></LocaleText></p>
				</div>
			</div>
		</div>

		<!-- Add New Route Card -->
		<div class="card border-0 shadow-sm rounded-4 mt-4">
			<div class="card-header bg-transparent border-0 p-4 pb-3">
				<h5 class="mb-0 d-flex align-items-center gap-2">
					<i class="bi bi-plus-circle"></i>
					<LocaleText t="Add New Route"></LocaleText>
					<span v-if="availableConfigs.length > 0" class="badge bg-success-subtle text-success-emphasis ms-2">
						{{ availableConfigs.length }} <LocaleText t="available"></LocaleText>
					</span>
				</h5>
			</div>
			<div class="card-body p-4">
				<!-- Info Banner about Shared Ports -->
				<div class="alert alert-info border-0 rounded-3 d-flex align-items-start gap-3 mb-4">
					<i class="bi bi-info-circle-fill fs-5 mt-1"></i>
					<div class="small">
						<strong>Multiple routes can share a single TCP port.</strong> 
						When you add a route with the same TCP port as an existing route, they will share the same tunnel server. 
						The server uses a routing protocol where clients identify their target WireGuard port at connection start.
					</div>
				</div>
				
				<!-- Configuration Selection -->
				<div class="row g-3 mb-4">
					<div class="col-12 col-md-6">
						<label class="form-label small text-muted d-flex align-items-center gap-1">
							<i class="bi bi-hdd-network me-1"></i>
							<LocaleText t="Configuration"></LocaleText>
						</label>
						<select class="form-select" v-model="newConfig.configName" :disabled="saving">
							<option value="">Select a configuration...</option>
							<option v-for="config in availableConfigs" :key="config.Name" :value="config.Name">
								{{ config.Name }} (Port {{ config.ListenPort }})
							</option>
						</select>
						<div class="form-text">Choose which WireGuard configuration to add a TCP route for</div>
					</div>
				</div>
				
				<!-- Port Settings -->
				<div class="row g-3 mb-4">
					<div class="col-12 col-md-6">
						<label class="form-label small text-muted d-flex align-items-center gap-1">
							<i class="bi bi-ethernet me-1"></i>
							<LocaleText t="TCP Port"></LocaleText>
						</label>
						<input type="number" 
						       class="form-control font-monospace" 
						       v-model.number="newConfig.tcp_port"
						       min="1" max="65535"
						       placeholder="443"
						       :disabled="saving">
						<div class="form-text">Port clients will connect to over TCP. Use an existing port to share the tunnel server.</div>
					</div>
					<div class="col-12 col-md-6">
						<label class="form-label small text-muted d-flex align-items-center gap-1">
							<i class="bi bi-hdd-network me-1"></i>
							<LocaleText t="WireGuard Port"></LocaleText>
							<span v-if="newConfig.configName" class="badge bg-success-subtle text-success-emphasis ms-2">Auto-filled</span>
						</label>
						<input type="number" 
						       class="form-control font-monospace" 
						       v-model.number="newConfig.wireguard_port"
						       min="1" max="65535"
						       placeholder="51820"
						       :disabled="saving"
						       readonly>
						<div class="form-text">WireGuard's UDP listen port (auto-filled from selected configuration)</div>
					</div>
				</div>
				
				<!-- Connection Settings -->
				<div class="row g-3 mb-4">
					<div class="col-12 col-md-6">
						<label class="form-label small text-muted d-flex align-items-center gap-1">
							<i class="bi bi-diagram-3 me-1"></i>
							<LocaleText t="Max Connections"></LocaleText>
						</label>
						<input type="number" 
						       class="form-control font-monospace" 
						       v-model.number="newConfig.max_connections"
						       min="1" max="10000"
						       placeholder="100"
						       :disabled="saving">
						<div class="form-text">Max concurrent TCP connections per UDP source (default: 100)</div>
					</div>
					<div class="col-12 col-md-6">
						<label class="form-label small text-muted d-flex align-items-center gap-1">
							<i class="bi bi-stack me-1"></i>
							<LocaleText t="Max Queue Size"></LocaleText>
						</label>
						<input type="number" 
						       class="form-control font-monospace" 
						       v-model.number="newConfig.max_queue_size"
						       min="1" max="10000"
						       placeholder="1000"
						       :disabled="saving">
						<div class="form-text">Max queued packets per connection (default: 1000)</div>
					</div>
				</div>
				
				<!-- Transport Options -->
				<div class="row g-3 mb-4">
					<div class="col-12">
						<label class="form-label small text-muted mb-2">
							<i class="bi bi-arrow-left-right me-1"></i>
							<LocaleText t="Transport Options"></LocaleText>
						</label>
						<div class="d-flex flex-wrap gap-4">
							<div class="form-check form-switch">
								<input class="form-check-input" 
								       type="checkbox" 
								       role="switch" 
								       id="newConfigUseWebSocket"
								       v-model="newConfig.use_websocket"
								       :disabled="saving">
								<label class="form-check-label" for="newConfigUseWebSocket">
									<i class="bi bi-globe me-1"></i>
									<LocaleText t="WebSocket Transport"></LocaleText>
								</label>
								<div class="form-text small mt-1">Wrap traffic in WebSocket frames for better firewall/proxy compatibility</div>
							</div>
							<div class="form-check form-switch">
								<input class="form-check-input" 
								       type="checkbox" 
								       role="switch" 
								       id="newConfigUseTls"
								       v-model="newConfig.use_tls"
								       :disabled="saving">
								<label class="form-check-label" for="newConfigUseTls">
									<i class="bi bi-shield-lock me-1"></i>
									<LocaleText t="TLS Encryption"></LocaleText>
								</label>
								<div class="form-text small mt-1">Encrypt traffic using TLS/SSL. Auto-generates self-signed certificate if none provided. When combined with WebSocket, creates WSS.</div>
							</div>
						</div>
					</div>
				</div>
				
				<!-- TLS Certificate Settings (shown when TLS is enabled) -->
				<div v-if="newConfig.use_tls" class="card bg-body-secondary border-0 rounded-3 p-4 mb-4">
					<h6 class="mb-3 d-flex align-items-center gap-2">
						<i class="bi bi-file-earmark-lock text-warning"></i>
						<LocaleText t="TLS Certificate Settings"></LocaleText>
						<span class="badge bg-secondary-subtle text-secondary-emphasis ms-auto">Optional</span>
					</h6>
					
					<!-- Use Standard SSL Locations Toggle -->
					<div class="mb-3">
						<div class="form-check form-switch">
							<input class="form-check-input" 
							       type="checkbox" 
							       id="useStandardSSL"
							       v-model="newConfig.use_standard_ssl"
							       :disabled="saving">
							<label class="form-check-label" for="useStandardSSL">
								<strong><LocaleText t="Use Standard SSL Certificate Locations"></LocaleText></strong>
							</label>
						</div>
						<div v-if="newConfig.use_standard_ssl" class="form-text ms-4 mt-2">
							<LocaleText t="Server will search standard locations for cert.pem and key.pem files in priority order:"></LocaleText>
							<ul class="mb-0 mt-2 small">
								<li v-for="location in standardSSLLocations" :key="location" class="font-monospace">{{ location }}/cert.pem, {{ location }}/key.pem</li>
							</ul>
							<div class="mt-2">
								<LocaleText t="If not found in standard locations, a self-signed certificate will be auto-generated."></LocaleText>
							</div>
						</div>
					</div>
					
					<!-- Custom Certificate Paths (shown when not using standard locations) -->
					<div v-if="!newConfig.use_standard_ssl" class="row g-3">
						<div class="col-12 col-md-6">
							<label class="form-label small text-muted d-flex align-items-center gap-1">
								<i class="bi bi-file-earmark-lock me-1"></i>
								<LocaleText t="Certificate Path"></LocaleText>
								<span class="text-muted ms-1">(optional)</span>
							</label>
							<input type="text" 
							       class="form-control font-monospace" 
							       v-model="newConfig.tls_cert_path"
							       placeholder="Auto-generated if empty"
							       :disabled="saving">
							<div class="form-text">Path to TLS certificate (PEM). Leave empty to auto-generate self-signed.</div>
						</div>
						<div class="col-12 col-md-6">
							<label class="form-label small text-muted d-flex align-items-center gap-1">
								<i class="bi bi-key me-1"></i>
								<LocaleText t="Private Key Path"></LocaleText>
								<span class="text-muted ms-1">(optional)</span>
							</label>
							<input type="text" 
							       class="form-control font-monospace" 
							       v-model="newConfig.tls_key_path"
							       placeholder="Auto-generated if empty"
							       :disabled="saving">
							<div class="form-text">Path to TLS private key (PEM). Leave empty to auto-generate self-signed.</div>
						</div>
						<div class="col-12">
							<label class="form-label small text-muted d-flex align-items-center gap-1">
								<i class="bi bi-file-earmark-check me-1"></i>
								<LocaleText t="CA Certificate Path"></LocaleText>
								<span class="text-muted ms-1">(optional)</span>
							</label>
							<input type="text" 
							       class="form-control font-monospace" 
							       v-model="newConfig.tls_ca_path"
							       placeholder="/etc/ssl/certs/ca.crt"
							       :disabled="saving">
							<div class="form-text">Path to CA certificate for client verification (optional, for mutual TLS)</div>
						</div>
					</div>
				</div>
				
				<!-- Action Button -->
				<div class="d-flex justify-content-end pt-3 border-top">
					<button class="btn btn-primary btn-lg px-4" 
					        @click="enableRoute" 
					        :disabled="saving || !newConfig.configName">
						<span v-if="saving" class="spinner-border spinner-border-sm me-2"></span>
						<i v-else class="bi bi-plus-lg me-2"></i>
						<LocaleText t="Add Route"></LocaleText>
					</button>
				</div>
			</div>
		</div>
	</template>
	</div>
</div>
</template>

<style scoped>
.pulse-dot {
	width: 8px;
	height: 8px;
	border-radius: 50%;
	animation: pulse 2s ease-in-out infinite;
}

@keyframes pulse {
	0%, 100% { opacity: 1; }
	50% { opacity: 0.5; }
}

.font-monospace {
	font-family: 'SF Mono', 'Monaco', 'Inconsolata', 'Fira Mono', 'Droid Sans Mono', monospace;
}
</style>
