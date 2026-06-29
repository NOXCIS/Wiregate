<script>
import {fetchGet, fetchPost} from "@/utilities/fetch.js";
import {API} from "@/utilities/apiRoutes.js";
import {DashboardConfigurationStore} from "@/stores/DashboardConfigurationStore.js";
import LocaleText from "@/components/text/localeText.vue";
import PeerSettingsDropdownTool
	from "@/components/configurationComponents/peerSettingsDropdownComponents/peerSettingsDropdownTool.vue";

export default {
	name: "peerSettingsDropdown",
	components: {PeerSettingsDropdownTool, LocaleText},
	setup(){
		const dashboardStore = DashboardConfigurationStore()
		return {dashboardStore}
	},
	props: {
		Peer: Object
	},
	data(){
		return{
			deleteBtnDisabled: false,
			restrictBtnDisabled: false,
			allowAccessBtnDisabled: false,
			confirmDelete: false,
			showTlsOptions: false,
			tlsAllowSelfSigned: true, // Default to allow self-signed for easier setup
			tlsSkipVerification: false
		}
	},
	methods: {
		downloadPeer(){
			const params = {
				id: this.Peer.id
			}
			// Add TLS verification options if configured
			if (this.tlsSkipVerification) {
				params.tls_skip_verification = true
			} else if (this.tlsAllowSelfSigned) {
				params.tls_allow_self_signed = true
			}
			
			fetchGet(API.downloadPeer(this.$route.params.id), params, (res) => {
				if (res.status){
					const blob = new Blob([res.data.file], { type: "text/plain" });
					const jsonObjectUrl = URL.createObjectURL(blob);
					const filename = `${res.data.fileName}.conf`;
					const anchorEl = document.createElement("a");
					anchorEl.href = jsonObjectUrl;
					anchorEl.download = filename;
					anchorEl.click();
					this.dashboardStore.newMessage("WGDashboard", "Peer download started", "success")
				}else{
					this.dashboardStore.newMessage("Server", res.message, "danger")
				}
			})
		},
		downloadQRCode(emit){
			const params = {
				id: this.Peer.id
			}
			// Add TLS verification options if configured
			if (this.tlsSkipVerification) {
				params.tls_skip_verification = true
			} else if (this.tlsAllowSelfSigned) {
				params.tls_allow_self_signed = true
			}
			
			fetchGet(API.downloadPeer(this.$route.params.id), params, (res) => {
				if (res.status){
					this.$emit(emit, res.data.file)					
				}else{
					this.dashboardStore.newMessage("Server", res.message, "danger")
				}
			})
		},
		deletePeer(){
			this.deleteBtnDisabled = true
			fetchPost(API.deletePeers(this.$route.params.id), {
				peers: [this.Peer.id]
			}, (res) => {
				this.dashboardStore.newMessage("Server", res.message, res.status ? "success":"danger")
				this.$emit("refresh")
				this.deleteBtnDisabled = false
			})
		},
		restrictPeer(){
			this.restrictBtnDisabled = true
			fetchPost(API.restrictPeers(this.$route.params.id), {
				peers: [this.Peer.id]
			}, (res) => {
				this.dashboardStore.newMessage("Server", res.message, res.status ? "success":"danger")
				this.$emit("refresh")
				this.restrictBtnDisabled = false
			})
		},
		allowAccessPeer(){
			this.allowAccessBtnDisabled = true
			fetchPost(API.allowAccessPeers(this.$route.params.id), {
				peers: [this.Peer.id]
			}, (res) => {
				this.dashboardStore.newMessage("Server", res.message, res.status ? "success":"danger")
				this.$emit("refresh")
				this.allowAccessBtnDisabled = false
			})
		},
		handleTlsSkipVerificationChange(){
			if(this.tlsSkipVerification) {
				this.tlsAllowSelfSigned = false
			}
		}
	}
}
</script>

<template>
	<ul class="dropdown-menu mt-2 shadow-lg d-block rounded-3" style="max-width: 200px">
		
		<template v-if="!this.Peer.restricted">
			<template v-if="!this.confirmDelete">
				<template v-if="this.Peer.status === 'running'">
					<li style="font-size: 0.8rem; padding-left: var(--bs-dropdown-item-padding-x); padding-right: var(--bs-dropdown-item-padding-x);">
				<span class="text-body d-flex">
						<i class="bi bi-box-arrow-in-right"></i>
						<span class="ms-auto">
							{{this.Peer.endpoint}}
						</span>
				</span>
					</li>
					<li><hr class="dropdown-divider"></li>
				</template>
				<template v-if="!this.Peer.private_key">
					<li>
						<small class="w-100 dropdown-item text-muted"
						       style="white-space: break-spaces; font-size: 0.7rem">
							<LocaleText t="Download & QR Code is not available due to no private key set for this peer"></LocaleText>
						</small>
					</li>
				</template>
				<template v-else>
					<li>
						<div class="text-center text-muted">
							
						</div>
						<div class="d-flex" style="padding-left: var(--bs-dropdown-item-padding-x); padding-right: var(--bs-dropdown-item-padding-x);">
							<PeerSettingsDropdownTool icon="bi-download" 
							                          title="Download"
							                          @click="this.downloadPeer()"></PeerSettingsDropdownTool>
							<PeerSettingsDropdownTool icon="bi-qr-code" 
							                          title="QR Code"
							                          @click="this.downloadQRCode('qrcode')"></PeerSettingsDropdownTool>
							<PeerSettingsDropdownTool icon="bi-body-text" 
							                          title="Configuration File"
							                          @click="this.downloadQRCode('configurationFile')"></PeerSettingsDropdownTool>
							<PeerSettingsDropdownTool icon="bi-share" 
							                          title="Share"
							                          @click="this.$emit('share')"></PeerSettingsDropdownTool>
						</div>
					</li>
					<!-- TLS Verification Options (shown when TCP tunnel is enabled) -->
					<li v-if="this.Peer.wgtcptunnel_enabled" class="px-3 py-2">
						<small class="text-muted d-block mb-2">
							<i class="bi bi-shield-lock me-1"></i>
							<LocaleText t="TLS Verification"></LocaleText>
						</small>
						<div class="form-check form-switch form-switch-sm">
							<input class="form-check-input" 
							       type="checkbox" 
							       role="switch" 
							       id="tlsAllowSelfSigned"
							       v-model="this.tlsAllowSelfSigned"
							       :disabled="this.tlsSkipVerification">
							<label class="form-check-label" for="tlsAllowSelfSigned" style="font-size: 0.75rem;">
								<LocaleText t="Allow Self-Signed"></LocaleText>
							</label>
						</div>
						<div class="form-check form-switch form-switch-sm">
							<input class="form-check-input" 
							       type="checkbox" 
							       role="switch" 
							       id="tlsSkipVerification"
							       v-model="this.tlsSkipVerification"
							       @change="this.handleTlsSkipVerificationChange">
							<label class="form-check-label text-warning" for="tlsSkipVerification" style="font-size: 0.75rem;">
								<LocaleText t="Skip Verification (Insecure)"></LocaleText>
							</label>
						</div>
						<small class="text-muted d-block mt-1" style="font-size: 0.65rem;">
							<LocaleText t="Configure TLS certificate verification for client connections"></LocaleText>
						</small>
					</li>
				</template>
				<li><hr class="dropdown-divider"></li>
				<li>
					<a class="dropdown-item d-flex" role="button"
					   @click="this.$emit('setting')"
					>
						<i class="me-auto bi bi-pen"></i> <LocaleText t="Peer Settings"></LocaleText>
					</a>
				</li>
				<li>
					<a class="dropdown-item d-flex" role="button"
					   @click="this.$emit('jobs')"
					>
						<i class="me-auto bi bi-app-indicator"></i> <LocaleText t="Schedule Jobs"></LocaleText>
					</a>
				</li>
				<li>
					<a class="dropdown-item d-flex"
					   role="button"
					   @click="this.$emit('rateLimit')"
					>
						<i class="me-auto bi bi-speedometer2"></i> <LocaleText t="Rate Limit"></LocaleText>
					</a>
				</li>
				<li><hr class="dropdown-divider"></li>
				<li>
					<a class="dropdown-item d-flex text-warning"
					   @click="this.restrictPeer()"
					   :class="{disabled: this.restrictBtnDisabled}"
					   role="button">
						<i class="me-auto bi bi-lock"></i>
						<LocaleText t="Restrict Access" v-if="!this.restrictBtnDisabled"></LocaleText>
						<LocaleText t="Restricting..." v-else></LocaleText>

					</a>
				</li>
				<li>
					<a class="dropdown-item d-flex fw-bold text-danger"
					   @click="this.confirmDelete = true"
					   :class="{disabled: this.deleteBtnDisabled}"
					   role="button">
						<i class="me-auto bi bi-trash"></i>
						<LocaleText t="Delete" v-if="!this.deleteBtnDisabled"></LocaleText>
						<LocaleText t="Deleting..." v-else></LocaleText>
					</a>
				</li>
			</template>
			<template v-else>
				<li class="confirmDelete">
					<p style="white-space: break-spaces" class="mb-2 d-block fw-bold">
						<LocaleText t="Are you sure to delete this peer?"></LocaleText>
					</p>
					<div class="d-flex w-100 gap-2">
						<button
							@click="this.deletePeer()"
							:disabled="this.deleteBtnDisabled"
							class="flex-grow-1 ms-auto btn btn-sm bg-danger">
							<LocaleText t="Yes"></LocaleText>
						</button>
						<button
							:disabled="this.deleteBtnDisabled"
							@click="this.confirmDelete = false"
							class="flex-grow-1 btn btn-sm bg-secondary-subtle text-secondary-emphasis border border-secondary-subtle">
							<LocaleText t="No"></LocaleText>
						</button>
						
					</div>
				</li>
			</template>
		</template>
		<template v-else>
			<li>
				<a class="dropdown-item d-flex text-warning"
				   @click="this.allowAccessPeer()"
				   :class="{disabled: this.allowAccessBtnDisabled}"
				   role="button">
					<i class="me-auto bi bi-unlock"></i>
					<LocaleText t="Allow Access" v-if="!this.allowAccessBtnDisabled"></LocaleText>
					<LocaleText t="Allowing Access..." v-else></LocaleText>
				</a>
			</li>
		</template>
	</ul>
</template>

<style scoped>
.dropdown-menu{
	right: 1rem;
	min-width: 200px;
}

.dropdown-item.disabled, .dropdown-item:disabled{
	opacity: 0.7;
}

.confirmDelete{
	padding: var(--bs-dropdown-item-padding-y) var(--bs-dropdown-item-padding-x);
}
</style>