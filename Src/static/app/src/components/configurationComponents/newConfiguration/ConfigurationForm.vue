<script>
import LocaleText from "@/components/text/localeText.vue";

export default {
  name: "ConfigurationForm",
  components: { LocaleText },
  props: {
    configurationName: { type: String, required: true },
    listenPort: { type: [String, Number], default: "" },
    address: { type: String, default: "" },
    privateKey: { type: String, default: "" },
    publicKey: { type: String, default: "" },
    protocol: { type: String, default: "wg" },
    torEnabled: { type: Boolean, default: false },
    isManualIPTables: { type: Boolean, default: false },
    loading: { type: Boolean, default: false },
    error: { type: Boolean, default: false },
    errorMessage: { type: String, default: "" },
    numberOfAvailableIPs: { type: String, default: "0" },
    isConfigNameValid: { type: Boolean, default: false },
    isConfigNameInvalid: { type: Boolean, default: false },
    isListenPortValid: { type: Boolean, default: false },
    isListenPortInvalid: { type: Boolean, default: false },
    isAddressValid: { type: Boolean, default: false },
    isAddressInvalid: { type: Boolean, default: false },
  },
  emits: [
    "update:configurationName",
    "update:listenPort",
    "update:address",
    "update:privateKey",
    "update:protocol",
    "toggleIptables",
    "generateKeypair",
    "uploadFile",
    "validateListenPort",
  ],
  methods: {
    onConfigurationNameInput(e) {
      this.$emit("update:configurationName", e.target.value);
    },
    onListenPortInput(e) {
      this.$emit("update:listenPort", e.target.value);
      this.$emit("validateListenPort", e);
    },
    onAddressInput(e) {
      this.$emit("update:address", e.target.value);
    },
    onPrivateKeyInput(e) {
      this.$emit("update:privateKey", e.target.value);
    },
    selectProtocol(proto) {
      this.$emit("update:protocol", proto);
    },
  },
};
</script>

<template>
  <div>
    <!-- Header Section -->
    <div class="mb-4 d-flex align-items-center justify-content-between">
      <h3 class="mb-0 text-body">
        <LocaleText t="New Configuration"></LocaleText>
      </h3>
      <div class="d-flex gap-2">
        <button
          class="titleBtn py-2 text-decoration-none btn text-primary-emphasis bg-primary-subtle rounded-3 border-1 border-primary-subtle"
          @click="$emit('uploadFile')"
          type="button"
          aria-expanded="false"
        >
          <i class="bi bi-upload me-2"></i>
          <LocaleText t="Upload File"></LocaleText>
        </button>
        <input type="file" id="fileUpload" multiple class="d-none" accept=".conf" />
      </div>
    </div>

    <!-- Protocol Selection -->
    <div class="card rounded-3 shadow">
      <div class="card-header">
        <LocaleText t="Protocol"></LocaleText>
      </div>
      <div class="card-body d-flex gap-2 protocolBtnGroup">
        <a
          @click="selectProtocol('wg')"
          :class="{ 'opacity-30': protocol !== 'wg' }"
          class="btn btn-primary wireguardBg border-0"
          style="flex-basis: 100%"
        >
          <i class="bi bi-check-circle-fill me-2" v-if="protocol === 'wg'"></i>
          <i class="bi bi-circle me-2" v-else></i>
          <strong>WireGuard</strong>
        </a>
        <a
          @click="selectProtocol('awg')"
          :class="{ 'opacity-30': protocol !== 'awg' }"
          class="btn btn-primary amneziawgBg border-0"
          style="flex-basis: 100%"
        >
          <i class="bi bi-check-circle-fill me-2" v-if="protocol === 'awg'"></i>
          <i class="bi bi-circle me-2" v-else></i>
          <strong>AmneziaWG</strong>
        </a>
        <a
          @click="$emit('toggleIptables')"
          :class="{
            'btn-success': torEnabled,
            'btn-secondary': !torEnabled,
            'opacity-30': !torEnabled || isManualIPTables,
          }"
          class="btn border-0 torBg d-flex align-items-center justify-content-center position-relative"
          style="flex-basis: 100%"
          :disabled="isManualIPTables"
        >
          <i class="bi bi-check-circle-fill me-2" v-if="torEnabled"></i>
          <i class="bi bi-circle me-2" v-else></i>
          <strong class="d-flex tor-logo align-items-center"></strong>
        </a>
      </div>
    </div>

    <!-- Configuration Name -->
    <div class="card rounded-3 shadow">
      <div class="card-header">
        <LocaleText t="Configuration Name"></LocaleText>
      </div>
      <div class="card-body">
        <input
          type="text"
          class="form-control"
          :class="{
            'is-invalid': isConfigNameInvalid,
            'is-valid': isConfigNameValid,
          }"
          placeholder="ex. wg1"
          id="ConfigurationName"
          autocomplete="off"
          aria-label="Configuration Name"
          :value="configurationName"
          @input="onConfigurationNameInput"
          :disabled="loading"
          required
        />
        <div class="invalid-feedback">
          <div v-if="error">{{ errorMessage }}</div>
          <div v-else>
            <LocaleText
              t="Configuration name is invalid. Possible reasons:"
            ></LocaleText>
            <ul class="mb-0">
              <li>
                <LocaleText t="Configuration name already exists."></LocaleText>
              </li>
              <li>
                <LocaleText
                  t="Configuration name can only contain 15 lower/uppercase alphabet, numbers, underscore, equal sign, plus sign, period, and hyphen."
                ></LocaleText>
              </li>
            </ul>
          </div>
        </div>
      </div>
    </div>

    <!-- Listen Port -->
    <div class="card rounded-3 shadow">
      <div class="card-header">
        <LocaleText t="Listen Port"></LocaleText>
      </div>
      <div class="card-body">
        <input
          type="number"
          class="form-control"
          :class="{
            'is-invalid': isListenPortInvalid,
            'is-valid': isListenPortValid,
          }"
          placeholder="0-65353"
          id="ListenPort"
          autocomplete="off"
          aria-label="Listen Port"
          :value="listenPort"
          @input="onListenPortInput"
          :disabled="loading"
          min="1"
          max="65353"
          required
        />
        <div class="invalid-feedback">
          <div v-if="error">{{ errorMessage }}</div>
          <div v-else>
            <LocaleText t="Invalid port"></LocaleText>
          </div>
        </div>
      </div>
    </div>

    <!-- Private/Public Key -->
    <div class="card rounded-3 shadow">
      <div class="card-header">
        <LocaleText t="Private Key"></LocaleText> &
        <LocaleText t="Public Key"></LocaleText>
      </div>
      <div class="card-body" style="font-family: var(--bs-font-monospace)">
        <div class="mb-2">
          <label class="text-muted fw-bold mb-1" for="PrivateKey">
            <small><LocaleText t="Private Key"></LocaleText></small>
          </label>
          <div class="input-group">
            <input
              type="text"
              class="form-control"
              id="PrivateKey"
              autocomplete="off"
              aria-label="Private Key"
              :value="privateKey"
              @input="onPrivateKeyInput"
              :disabled="loading"
            />
            <button
              class="btn btn-outline-primary"
              type="button"
              title="Regenerate Private Key"
              @click="$emit('generateKeypair')"
              :disabled="loading"
            >
              <i class="bi bi-arrow-repeat"></i>
            </button>
          </div>
        </div>
        <div>
          <label class="text-muted fw-bold mb-1" for="PublicKey">
            <small><LocaleText t="Public Key"></LocaleText></small>
          </label>
          <input
            type="text"
            class="form-control"
            id="PublicKey"
            autocomplete="off"
            aria-label="Public Key"
            :value="publicKey"
            disabled
          />
        </div>
      </div>
    </div>

    <!-- IP Address/CIDR -->
    <div class="card rounded-3 shadow">
      <div class="card-header d-flex align-items-center">
        <LocaleText t="IP Address/CIDR"></LocaleText>
        <span class="badge rounded-pill text-bg-success ms-auto">
          {{ numberOfAvailableIPs }} Available IPs
        </span>
      </div>
      <div class="card-body">
        <input
          type="text"
          class="form-control"
          :class="{
            'is-invalid': isAddressInvalid,
            'is-valid': isAddressValid,
          }"
          placeholder="Ex: 10.0.0.1/24"
          id="Address"
          autocomplete="off"
          aria-label="IP Address/CIDR"
          :value="address"
          @input="onAddressInput"
          :disabled="loading"
          required
        />
        <div class="invalid-feedback">
          <div v-if="error">{{ errorMessage }}</div>
          <div v-else>IP Address/CIDR is invalid</div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
</style>
