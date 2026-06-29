<template>
	<form data-form-type="other" autocomplete="off">
		<div class="ldap-settings">
		<div class="form-check form-switch mb-3">
			<input class="form-check-input" type="checkbox" v-model="settings.enabled" id="ldapEnabled">
			<label class="form-check-label" for="ldapEnabled">
				<LocaleText t="Enable LDAP Authentication"></LocaleText>
			</label>
		</div>

		<div v-if="settings.enabled" class="ldap-config">
			<div class="row g-3">
			<div class="col-md-8">
				<label for="ldapServer" class="form-label">
					<LocaleText t="LDAP Server"></LocaleText>
				</label>
				<input type="text" class="form-control" id="ldapServer" name="ldapServer" v-model="settings.server" placeholder="ldap.example.com" autocomplete="url">
			</div>

			<div class="col-md-4">
				<label for="ldapPort" class="form-label">
					<LocaleText t="Port"></LocaleText>
				</label>
				<input type="number" class="form-control" id="ldapPort" name="ldapPort" v-model="settings.port" placeholder="389">
			</div>

				<div class="col-12">
					<div class="form-check form-switch">
						<input class="form-check-input" type="checkbox" v-model="settings.use_ssl" id="useSSL">
						<label class="form-check-label" for="useSSL">
							<LocaleText t="Use SSL/LDAPS"></LocaleText>
						</label>
					</div>
				</div>

			<div class="col-12">
				<label for="ldapDomain" class="form-label">
					<LocaleText t="Domain"></LocaleText>
				</label>
				<input type="text" class="form-control" id="ldapDomain" name="ldapDomain" v-model="settings.domain" placeholder="example.com" autocomplete="off">
			</div>

			<div class="col-12">
				<label for="ldapBindDn" class="form-label">
					<LocaleText t="Bind DN"></LocaleText>
				</label>
				<input type="text" class="form-control" id="ldapBindDn" name="ldapBindDn" v-model="settings.bind_dn" 
					   placeholder="CN=Service Account,OU=Users,DC=example,DC=com" autocomplete="off">
			</div>

			<div class="col-12">
				<label for="ldapBindPassword" class="form-label">
					<LocaleText t="Bind Password"></LocaleText>
				</label>
				<input type="password" class="form-control" id="ldapBindPassword" name="ldapBindPassword" v-model="settings.bind_password" autocomplete="off">
			</div>

			<div class="col-12">
				<label for="ldapSearchBase" class="form-label">
					<LocaleText t="Search Base"></LocaleText>
				</label>
				<input type="text" class="form-control" id="ldapSearchBase" name="ldapSearchBase" v-model="settings.search_base" 
					   placeholder="DC=example,DC=com" autocomplete="off">
			</div>

			<div class="col-12">
				<label for="ldapAttrUsername" class="form-label">
					<LocaleText t="Username Attribute"></LocaleText>
				</label>
				<input type="text" class="form-control" id="ldapAttrUsername" name="ldapAttrUsername" v-model="settings.attr_username" 
					   placeholder="sAMAccountName" autocomplete="off">
			</div>

			<div class="col-12">
				<label for="ldapSearchFilter" class="form-label">
					<LocaleText t="Search Filter"></LocaleText>
				</label>
				<input type="text" class="form-control" id="ldapSearchFilter" name="ldapSearchFilter" v-model="settings.search_filter" 
					   placeholder="(sAMAccountName=%s)" autocomplete="off">
			</div>

				<div class="col-12">
					<div class="form-check form-switch">
						<input class="form-check-input" type="checkbox" v-model="settings.require_group" id="requireGroup">
						<label class="form-check-label" for="requireGroup">
							<LocaleText t="Require Group Membership"></LocaleText>
						</label>
					</div>
				</div>

			<div class="col-12" v-if="settings.require_group">
				<label for="ldapGroupDn" class="form-label">
					<LocaleText t="Group DN"></LocaleText>
				</label>
				<input type="text" class="form-control" id="ldapGroupDn" name="ldapGroupDn" v-model="settings.group_dn" 
					   placeholder="CN=WireGate Users,OU=Groups,DC=example,DC=com" autocomplete="off">
			</div>

			<div class="col-12 d-flex gap-2">
				<button id="testLdapConnectionBtn" class="btn btn-secondary" @click="testConnection" :disabled="testing" aria-label="Test LDAP connection">
					{{ testing ? 'Testing...' : 'Test Connection' }}
				</button>
				<button id="saveLdapSettingsBtn" class="btn btn-primary" @click="saveSettings" :disabled="saving" aria-label="Save LDAP settings">
					{{ saving ? 'Saving...' : 'Save Settings' }}
				</button>
			</div>
			</div>
		</div>
	</div>
	</form>
</template>

<script>
import {fetchGet, fetchPost} from "@/utilities/fetch.js";
import {API} from "@/utilities/apiRoutes.js";
import LocaleText from "@/components/text/localeText.vue";
import {DashboardConfigurationStore} from "@/stores/DashboardConfigurationStore.js";

export default {
	name: 'LDAPSettings',
	components: {
		LocaleText
	},
	setup() {
		const store = DashboardConfigurationStore();
		return { store };
	},
	data() {
		return {
			settings: {
				enabled: false,
				server: '',
				port: '389',
				use_ssl: false,
				domain: '',
				bind_dn: '',
				bind_password: '',
				search_base: '',
				search_filter: '(sAMAccountName=%s)',
				attr_username: 'sAMAccountName',
				require_group: false,
				group_dn: ''
			},
			testing: false,
			saving: false
		}
	},
	async mounted() {
		try {
			await new Promise((resolve, reject) => {
				fetchGet(API.getLDAPSettings, undefined, (response) => {
					if (response && response.status !== undefined) {
						if (response.status) {
							this.settings = { ...this.settings, ...response.data }
							resolve()
						} else {
							reject(new Error(response.message || 'Unknown error'))
						}
					} else {
						reject(new Error('Invalid response format'))
					}
				})
			})
		} catch (error) {
			console.error('Failed to load LDAP settings:', error)
			this.store.newMessage('LDAP Settings', 
						   'Failed to load LDAP settings: ' + error.message, 'error')
		}
	},
	methods: {
		async testConnection() {
			this.testing = true
			try {
				await new Promise((resolve, reject) => {
					fetchPost(API.testLDAPConnection, this.settings, (response) => {
						if (response && response.status !== undefined) {
							if (response.status) {
								this.store.newMessage('LDAP Connection Test', 
											   'Connection successful!', 'success')
								resolve()
							} else {
								reject(new Error(response.message || 'Connection failed'))
							}
						} else {
							reject(new Error('Invalid response format'))
						}
					})
				})
			} catch (error) {
				this.store.newMessage('LDAP Connection Test', 
							   `Connection failed: ${error.message}`, 'error')
			} finally {
				this.testing = false
			}
		},
		async saveSettings() {
			this.saving = true
			try {
				await new Promise((resolve, reject) => {
					fetchPost(API.saveLDAPSettings, this.settings, (response) => {
						if (response && response.status !== undefined) {
							if (response.status) {
								this.store.newMessage('LDAP Settings', 
											   'Settings saved successfully!', 'success')
								resolve()
							} else {
								reject(new Error(response.message || 'Failed to save settings'))
							}
						} else {
							reject(new Error('Invalid response format'))
						}
					})
				})
			} catch (error) {
				this.store.newMessage('LDAP Settings', 
							   `Failed to save settings: ${error.message}`, 'error')
			} finally {
				this.saving = false
			}
		}
	}
}
</script> 