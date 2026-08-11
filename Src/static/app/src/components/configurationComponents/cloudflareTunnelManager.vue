<script setup>
import { ref, computed, onMounted } from 'vue'
import { fetchGet, fetchPost } from '@/utilities/fetch.js'
import { API } from '@/utilities/apiRoutes.js'
import { DashboardConfigurationStore } from '@/stores/DashboardConfigurationStore.js'
import LocaleText from '@/components/text/localeText.vue'

const props = defineProps({
	configurationInfo: Object
})

const emit = defineEmits(['close', 'refresh'])

const dashboardStore = DashboardConfigurationStore()
const loading = ref(false)
const saving = ref(false)
const verifying = ref(false)

// Cloudflare status
const status = ref({
	routes: [],
	route_count: 0,
	cloudflared: { running: false, pid: null, last_log: [] },
	api_configured: false,
	account_id: null,
	zone: null
})

// Settings
const settings = ref({
	api_token: '',
	account_id: '',
	zone: '',
	api_token_from_env: false,
	encryption_configured: false,
	tunnel_token_from_env: false
})

// Current config form
const form = ref({
	hostname: '',
	zone: '',
	tcp_port: 443,
	managed: 'api',
	tunnel_token: '',
	service_token_id: ''
})

const settingsOpen = ref(false)

const fetchStatus = async () => {
	loading.value = true
	await fetchGet(API.cloudflareTunnelStatus, {}, (res) => {
		if (res.status && res.data) {
			status.value = res.data
		}
		loading.value = false
	})
}

const fetchSettings = async () => {
	await fetchGet(API.cloudflareSettings, {}, (res) => {
		if (res.status && res.data) {
			// Never surface the masked server secret into the editable field;
			// an empty field means "keep the current token" (backend: empty
			// api_token is skipped, only a non-empty value is stored).
			settings.value = { ...res.data, api_token: '' }
		}
	})
}

const isCurrentConfigActive = computed(() => {
	return status.value.routes?.some(r => r.config_name === props.configurationInfo?.Name)
})

const currentRoute = computed(() => {
	return status.value.routes?.find(r => r.config_name === props.configurationInfo?.Name)
})

const saveSettings = async () => {
	saving.value = true
	const payload = {
		account_id: settings.value.account_id,
		zone: settings.value.zone
	}
	// Only send api_token when the user typed a new value; empty keeps the
	// current token (and never echoes the masked placeholder back to the API).
	if (settings.value.api_token !== '') {
		payload.api_token = settings.value.api_token
	}
	await fetchPost(API.cloudflareSettings, payload, (res) => {
		if (res.status) {
			dashboardStore.newMessage('Cloudflare', 'Settings saved', 'success')
			settingsOpen.value = false
			settings.value.api_token = ''
			fetchSettings()
			fetchStatus()
		} else {
			dashboardStore.newMessage('Cloudflare', res.message || 'Failed to save settings', 'danger')
		}
		saving.value = false
	})
}

const verify = async () => {
	verifying.value = true
	await fetchPost(API.cloudflareVerify, {}, (res) => {
		if (res.status) {
			dashboardStore.newMessage('Cloudflare', res.message || 'Token verified', 'success')
		} else {
			dashboardStore.newMessage('Cloudflare', res.message || 'Token verification failed', 'danger')
		}
		verifying.value = false
	})
}

const enableRoute = async () => {
	if (!form.value.tcp_port || form.value.tcp_port < 1 || form.value.tcp_port > 65535) {
		dashboardStore.newMessage('Cloudflare', 'Please enter a valid TCP port (1-65535)', 'danger')
		return
	}
	saving.value = true
	const payload = {
		tcp_port: form.value.tcp_port,
		managed: form.value.managed
	}
	if (form.value.hostname) payload.hostname = form.value.hostname
	if (form.value.zone) payload.zone = form.value.zone
	if (form.value.managed === 'token' && form.value.tunnel_token) payload.tunnel_token = form.value.tunnel_token
	if (form.value.service_token_id) payload.service_token_id = form.value.service_token_id

	await fetchPost(API.cloudflareTunnelEnable(props.configurationInfo.Name), payload, (res) => {
		if (res.status) {
			dashboardStore.newMessage('Cloudflare', `Tunnel enabled: ${res.data?.hostname || ''}`, 'success')
			fetchStatus()
			emit('refresh')
		} else {
			dashboardStore.newMessage('Cloudflare', res.message || 'Failed to enable tunnel', 'danger')
		}
		saving.value = false
	})
}

const disableRoute = async () => {
	saving.value = true
	await fetchPost(API.cloudflareTunnelDisable(props.configurationInfo.Name), {}, (res) => {
		if (res.status) {
			dashboardStore.newMessage('Cloudflare', `Tunnel disabled for ${props.configurationInfo.Name}`, 'success')
			fetchStatus()
			emit('refresh')
		} else {
			dashboardStore.newMessage('Cloudflare', res.message || 'Failed to disable tunnel', 'danger')
		}
		saving.value = false
	})
}

onMounted(async () => {
	await fetchStatus()
	await fetchSettings()
	// Prefill zone from settings
	form.value.zone = status.value.zone || ''
})
</script>

<template>
<div class="modal fade show d-block" tabindex="-1" style="backdrop-filter: blur(3px); background-color: rgba(0,0,0,0.5);">
	<div class="modal-dialog modal-lg modal-dialog-centered modal-dialog-scrollable">
		<div class="modal-content rounded-4 shadow-lg border-0">
			<!-- Header -->
			<div class="modal-header border-0 pb-0">
				<div class="d-flex align-items-center gap-2">
					<div class="rounded-circle bg-primary-subtle d-flex align-items-center justify-content-center"
					     style="width: 42px; height: 42px;">
						<i class="bi bi-cloud-fill text-primary fs-5"></i>
					</div>
					<div>
						<h5 class="modal-title mb-0">
							<LocaleText t="Cloudflare Tunnel"></LocaleText>
						</h5>
						<small class="text-muted">Zero Trust TCP carrier • no UDP needed</small>
					</div>
				</div>
				<button type="button" class="btn-close" @click="emit('close')"></button>
			</div>

			<div class="modal-body">
				<!-- Loading State -->
				<div v-if="loading" class="text-center py-5">
					<div class="spinner-border text-primary" role="status">
						<span class="visually-hidden">Loading...</span>
					</div>
				</div>

				<template v-else>
					<!-- Status Card -->
					<div class="card border-0 bg-body-tertiary rounded-3 mb-4">
						<div class="card-body">
							<div class="d-flex align-items-center justify-content-between mb-3">
								<h6 class="mb-0 d-flex align-items-center gap-2">
									<i class="bi bi-hdd-network-fill"></i>
									<LocaleText t="Cloudflare Status"></LocaleText>
								</h6>
								<span v-if="status.cloudflared?.running"
								      class="badge bg-success-subtle text-success-emphasis d-flex align-items-center gap-1">
									<span class="pulse-dot bg-success"></span>
									cloudflared running
								</span>
								<span v-else class="badge bg-secondary-subtle text-secondary-emphasis">
									cloudflared stopped
								</span>
							</div>

							<div class="row g-3">
								<div class="col-6 col-md-3">
									<div class="text-muted small">Routes</div>
									<div class="fw-semibold">
										<i class="bi bi-signpost-split me-1"></i>
										{{ status.route_count }}
									</div>
								</div>
								<div class="col-6 col-md-3">
									<div class="text-muted small">Account ID</div>
									<div class="fw-semibold font-monospace small">{{ status.account_id || '—' }}</div>
								</div>
								<div class="col-6 col-md-3">
									<div class="text-muted small">Zone</div>
									<div class="fw-semibold font-monospace small">{{ status.zone || '—' }}</div>
								</div>
								<div class="col-6 col-md-3">
									<div class="text-muted small">API</div>
									<div class="fw-semibold">
										<span v-if="status.api_configured" class="text-success">
											<i class="bi bi-check-circle me-1"></i>configured
										</span>
										<span v-else class="text-warning">
											<i class="bi bi-exclamation-triangle me-1"></i>missing
										</span>
									</div>
								</div>
							</div>

							<div v-if="status.cloudflared?.last_log?.length" class="mt-3">
								<div class="text-muted small mb-1">cloudflared log (last lines)</div>
								<pre class="bg-dark text-light rounded-3 p-2 mb-0 font-monospace"
								     style="max-height: 120px; overflow-y: auto; font-size: 0.7rem;">{{ status.cloudflared.last_log.join('\n') }}</pre>
							</div>
						</div>
					</div>

					<!-- Settings Button -->
					<div class="d-flex justify-content-end mb-3">
						<button class="btn btn-outline-secondary btn-sm" @click="settingsOpen = !settingsOpen">
							<i class="bi bi-gear me-1"></i><LocaleText t="Cloudflare Settings"></LocaleText>
						</button>
						<button class="btn btn-outline-primary btn-sm ms-2" @click="verify" :disabled="verifying">
							<span v-if="verifying" class="spinner-border spinner-border-sm me-1"></span>
							<i v-else class="bi bi-shield-check me-1"></i>Verify Token
						</button>
					</div>

					<!-- Settings Panel -->
					<div v-if="settingsOpen" class="card border-0 bg-body-tertiary rounded-3 mb-4">
						<div class="card-body">
							<h6 class="mb-3">Integration Settings</h6>
							<div class="alert alert-warning border-0 py-2 small" v-if="!settings.encryption_configured">
								<i class="bi bi-exclamation-triangle me-1"></i>
								Secrets are stored encrypted at rest; set <code>CF_ENC_KEY</code> in .env to
								save tokens from the dashboard (or set <code>CF_API_TOKEN</code> there directly).
							</div>
							<div class="row g-3">
								<div class="col-md-6">
									<label class="form-label small text-muted">API Token
										<span v-if="settings.api_token_from_env" class="badge bg-success-subtle text-success-emphasis ms-1">from .env</span>
									</label>
									<input type="password" class="form-control font-monospace"
									       v-model="settings.api_token" placeholder="(leave empty to keep current)">
									<div class="form-text">Cloudflare Tunnel:Edit + DNS:Edit, zone-scoped</div>
								</div>
								<div class="col-md-3">
									<label class="form-label small text-muted">Account ID</label>
									<input type="text" class="form-control font-monospace" v-model="settings.account_id">
								</div>
								<div class="col-md-3">
									<label class="form-label small text-muted">Zone</label>
									<input type="text" class="form-control font-monospace" v-model="settings.zone"
									       placeholder="example.com">
								</div>
							</div>
							<div class="mt-3 d-flex gap-2">
								<button class="btn btn-primary btn-sm" @click="saveSettings" :disabled="saving">
									<span v-if="saving" class="spinner-border spinner-border-sm me-2"></span>
									<i v-else class="bi bi-check-lg me-1"></i>Save Settings
								</button>
								<button class="btn btn-secondary btn-sm" @click="settingsOpen = false">Close</button>
							</div>
						</div>
					</div>

					<!-- Current Configuration Card -->
					<div class="card border-0 rounded-3 mb-4"
					     :class="isCurrentConfigActive ? 'bg-success-subtle' : 'bg-body-tertiary'">
						<div class="card-body">
							<div class="d-flex align-items-center justify-content-between mb-3">
								<h6 class="mb-0 d-flex align-items-center gap-2">
									<i class="bi bi-router-fill"></i>
									{{ configurationInfo.Name }}
								</h6>
								<span v-if="isCurrentConfigActive"
								      class="badge bg-success d-flex align-items-center gap-1">
									<i class="bi bi-check-circle-fill"></i>Exposed
								</span>
								<span v-else class="badge bg-secondary">Not Exposed</span>
							</div>

							<div v-if="currentRoute" class="alert alert-success border-0 mb-3">
								<div class="small">
									<strong>{{ currentRoute.hostname }}</strong>
									→ tcp://127.0.0.1:{{ currentRoute.service_port }}
									<span class="badge bg-secondary-subtle text-secondary-emphasis ms-2">{{ currentRoute.managed }}</span>
								</div>
								<div class="small text-muted mt-1">
									<i class="bi bi-info-circle me-1"></i>
									Clients dial <code class="font-monospace">{{ currentRoute.hostname }}:443 --web-socket --tls</code>
									(or use the relay script with <code>--peer-config</code>).
								</div>
							</div>

							<!-- Enable form (only when not active) -->
							<div v-if="!isCurrentConfigActive" class="row g-3 mb-3">
								<div class="col-md-4">
									<label class="form-label small text-muted">
										<i class="bi bi-ethernet me-1"></i>TCP Port (wg-tcp-tunnel)
									</label>
									<input type="number" class="form-control font-monospace"
									       v-model.number="form.tcp_port" min="1" max="65535" placeholder="443">
									<div class="form-text">Port the tunnel fronts; the server binds 127.0.0.1</div>
								</div>
								<div class="col-md-4">
									<label class="form-label small text-muted">
										<i class="bi bi-globe me-1"></i>Hostname
									</label>
									<input type="text" class="form-control font-monospace" v-model="form.hostname"
									       :placeholder="`${configurationInfo.Name.toLowerCase()}.${status.zone || 'zone'}`">
									<div class="form-text">Public hostname (default: &lt;config&gt;.&lt;zone&gt;)</div>
								</div>
								<div class="col-md-4">
									<label class="form-label small text-muted">
										<i class="bi bi-diagram-3 me-1"></i>Management
									</label>
									<select class="form-select" v-model="form.managed">
										<option value="api">API-managed (auto-provision)</option>
										<option value="token">Token-only (pre-provisioned)</option>
									</select>
								</div>
								<div v-if="form.managed === 'token'" class="col-12">
									<label class="form-label small text-muted">
										<i class="bi bi-key me-1"></i>Tunnel Token
									</label>
									<input type="password" class="form-control font-monospace"
									       v-model="form.tunnel_token"
									       :placeholder="settings.tunnel_token_from_env ? '(CF_TUNNEL_TOKEN from .env)' : 'eyJ...'">
									<div class="form-text">Token of a remote-managed tunnel (stored encrypted)</div>
								</div>
								<div class="col-12">
									<label class="form-label small text-muted">
										<i class="bi bi-shield-lock me-1"></i>Access Service Token ID (optional)
									</label>
									<input type="text" class="form-control font-monospace"
									       v-model="form.service_token_id"
									       placeholder="Service Auth token id for Access-gated hostnames">
									<div class="form-text">Emitted into peer configs so clients can authenticate natively</div>
								</div>
							</div>

							<!-- Action Buttons -->
							<div class="d-flex gap-2">
								<button v-if="!isCurrentConfigActive"
								        class="btn btn-primary flex-grow-1"
								        @click="enableRoute"
								        :disabled="saving">
									<span v-if="saving" class="spinner-border spinner-border-sm me-2"></span>
									<i v-else class="bi bi-plus-lg me-2"></i>
									<LocaleText t="Expose via Cloudflare"></LocaleText>
								</button>
								<button v-else
								        class="btn btn-danger flex-grow-1"
								        @click="disableRoute"
								        :disabled="saving">
									<span v-if="saving" class="spinner-border spinner-border-sm me-2"></span>
									<i v-else class="bi bi-trash me-2"></i>
									<LocaleText t="Remove Cloudflare Tunnel"></LocaleText>
								</button>
							</div>
						</div>
					</div>

					<!-- All Routes Card -->
					<div class="card border-0 bg-body-tertiary rounded-3" v-if="status.routes?.length">
						<div class="card-body">
							<h6 class="mb-3 d-flex align-items-center gap-2">
								<i class="bi bi-signpost-split-fill"></i>
								<LocaleText t="All Cloudflare Routes"></LocaleText>
								<span class="badge bg-primary-subtle text-primary-emphasis ms-auto">{{ status.routes.length }}</span>
							</h6>
							<div class="table-responsive">
								<table class="table table-sm table-hover mb-0">
									<thead class="table-light">
										<tr>
											<th class="border-0">Configuration</th>
											<th class="border-0">Hostname</th>
											<th class="border-0">Service</th>
											<th class="border-0">Mode</th>
											<th class="border-0">Status</th>
										</tr>
									</thead>
									<tbody>
										<tr v-for="route in status.routes" :key="route.config_name"
										    :class="{'table-success': route.config_name === configurationInfo.Name}">
											<td class="align-middle fw-semibold">{{ route.config_name }}</td>
											<td class="align-middle font-monospace small">{{ route.hostname }}</td>
											<td class="align-middle font-monospace small">tcp://127.0.0.1:{{ route.service_port }}</td>
											<td class="align-middle">
												<span class="badge bg-secondary-subtle text-secondary-emphasis">{{ route.managed }}</span>
											</td>
											<td class="align-middle">
												<span v-if="route.status === 'enabled'" class="badge bg-success-subtle text-success-emphasis">
													<i class="bi bi-check-circle me-1"></i>{{ route.status }}
												</span>
												<span v-else class="badge bg-warning-subtle text-warning-emphasis">{{ route.status }}</span>
											</td>
										</tr>
									</tbody>
								</table>
							</div>
						</div>
					</div>

					<!-- Info Box -->
					<div class="alert alert-info border-0 rounded-3 mt-4 mb-0 d-flex align-items-start gap-2">
						<i class="bi bi-info-circle-fill mt-1"></i>
						<div class="small">
							<strong>How it works:</strong> the dashboard provisions a remote-managed Cloudflare
							tunnel and exposes <code>tcp://127.0.0.1:&lt;port&gt;</code> public hostnames for enabled
							wg-tcp-tunnel configs. Clients connect with the native client
							(<code>wg-tcp-tunnel --web-socket --tls</code>) or via
							<code>scripts/client/cloudflare-relay.sh</code>. The raw TCP port binds 127.0.0.1 —
							it is only reachable through the Cloudflare carrier.
						</div>
					</div>
				</template>
			</div>

			<!-- Footer -->
			<div class="modal-footer border-0 pt-0">
				<button type="button" class="btn btn-secondary" @click="emit('close')">
					<i class="bi bi-x-lg me-1"></i><LocaleText t="Close"></LocaleText>
				</button>
				<button type="button" class="btn btn-outline-primary" @click="fetchStatus(); fetchSettings()">
					<i class="bi bi-arrow-clockwise me-1"></i><LocaleText t="Refresh"></LocaleText>
				</button>
			</div>
		</div>
	</div>
</div>
</template>

<style scoped>
.pulse-dot {
	width: 8px;
	height: 8px;
	border-radius: 50%;
	animation: pulse 2s infinite;
}

@keyframes pulse {
	0%, 100% { opacity: 1; }
	50% { opacity: 0.5; }
}

.font-monospace {
	font-family: 'SF Mono', 'Monaco', 'Inconsolata', 'Fira Mono', 'Droid Sans Mono', monospace;
}
</style>
