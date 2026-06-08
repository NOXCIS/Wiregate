<script>
import LocaleText from "@/components/text/localeText.vue";

export default {
  name: "AdvancedSettings",
  components: { LocaleText },
  props: {
    isAWGOpen: { type: Boolean, default: false },
    protocol: { type: String, default: "wg" },
    awgFields: { type: Object, default: () => ({}) },
    cpsFields: { type: Object, default: () => ({}) },
    autoGenerateCPS: { type: Boolean, default: true },
    descriptions: { type: Object, default: () => ({}) },
    awgFieldValidity: { type: Object, default: () => ({}) },
    cpsValidationClasses: { type: Object, default: () => ({}) },
  },
  emits: [
    "toggleAWGOpen",
    "update:awgField",
    "update:cpsField",
    "toggleCPS",
  ],
  methods: {
    getAWGValue(key) {
      return this.awgFields[key] ?? "";
    },
    getCPSValue(key) {
      return this.cpsFields[key] ?? "";
    },
    getAWGValidity(key) {
      return this.awgFieldValidity[key] || {};
    },
    onAWGInput(key, event) {
      this.$emit("update:awgField", { key, value: event.target.value });
    },
    onCPSInput(key, event) {
      this.$emit("update:cpsField", { key, value: event.target.value });
    },
  },
};
</script>

<template>
  <div v-if="protocol === 'awg'">
    <div
      class="card shadow"
      :class="{ 'rounded-3': isAWGOpen, 'rounded-pill': !isAWGOpen }"
    >
      <div
        @click="$emit('toggleAWGOpen')"
        class="card-header awg-header fw-bold d-flex justify-content-between align-items-center cursor-pointer"
        :class="{ 'rounded-3': !isAWGOpen }"
      >
        <LocaleText t="AmneziaWG Parameters"></LocaleText>
        <i
          :class="[
            'bi',
            isAWGOpen ? 'bi-chevron-up' : 'bi-chevron-down',
          ]"
        ></i>
      </div>

      <div v-show="isAWGOpen" class="card-body">
        <div
          v-for="key in ['Jc', 'Jmin', 'Jmax', 'S1', 'S2', 'H1', 'H2', 'H3', 'H4']"
          :key="key"
          class="mb-3"
        >
          <label :for="key" class="text-muted fw-bold mb-1">
            <small>{{ key }}</small>
          </label>
          <div v-if="descriptions[key]" class="form-text text-muted">
            <small>{{ descriptions[key] }}</small>
          </div>
          <input
            type="number"
            class="form-control"
            :class="getAWGValidity(key)"
            :value="getAWGValue(key)"
            @input="onAWGInput(key, $event)"
            :id="key"
            :placeholder="key"
            autocomplete="off"
            :aria-label="key"
          />
          <div class="invalid-feedback">
            <LocaleText :t="`Invalid value for ${key}`"></LocaleText>
          </div>
          <div class="valid-feedback">
            <LocaleText :t="`Valid value for ${key}`"></LocaleText>
          </div>
        </div>

        <!-- CPS Packets Section -->
        <hr class="my-4" />
        <div class="d-flex align-items-center mb-3">
          <h6 class="mb-0">
            <LocaleText
              t="AmneziaWG 1.5 CPS Packets (Optional)"
            ></LocaleText>
          </h6>
          <div class="form-check form-switch ms-auto">
            <input
              class="form-check-input"
              type="checkbox"
              role="switch"
              id="autoGenerateCPS"
              :checked="autoGenerateCPS"
              @change="$emit('toggleCPS')"
            />
            <label class="form-check-label" for="autoGenerateCPS">
              <small
                ><LocaleText
                  t="Auto-generate CPS packets"
                ></LocaleText
              ></small>
            </label>
          </div>
        </div>

        <div
          class="alert alert-info py-2 px-3"
          v-if="cpsFields.I1 || autoGenerateCPS"
        >
          <small>
            <i class="bi bi-info-circle me-2"></i>
            <LocaleText
              t="CPS packets enable protocol obfuscation by mimicking other protocols. Leave empty to use AmneziaWG 1.0."
            ></LocaleText>
          </small>
        </div>

        <div
          v-for="key in ['I1', 'I2', 'I3', 'I4', 'I5']"
          :key="key"
          class="mb-3"
        >
          <label :for="key" class="text-muted fw-bold mb-1">
            <small>{{ key }}</small>
          </label>
          <div v-if="descriptions[key]" class="form-text text-muted">
            <small>{{ descriptions[key] }}</small>
          </div>
          <input
            type="text"
            class="form-control"
            :class="cpsValidationClasses[key] || {}"
            :value="getCPSValue(key)"
            @input="onCPSInput(key, $event)"
            :id="key"
            :placeholder="key === 'I1' ? '<b 0xc0><c><t><r 16>' : key"
            autocomplete="off"
            :aria-label="key"
            :disabled="autoGenerateCPS"
          />
          <div class="invalid-feedback">
            <LocaleText :t="`Invalid CPS format for ${key}`"></LocaleText>
          </div>
          <div class="valid-feedback">
            <LocaleText :t="`Valid CPS format for ${key}`"></LocaleText>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
</style>
