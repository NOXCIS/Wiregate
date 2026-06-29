<script>
import LocaleText from "@/components/text/localeText.vue";

export default {
  name: "IpTablesScripts",
  components: { LocaleText },
  props: {
    selectedField: { type: String, default: null },
    hasUnsavedChanges: { type: Boolean, default: false },
    isManualIPTables: { type: Boolean, default: false },
    loading: { type: Boolean, default: false },
    scriptValues: {
      type: Object,
      default: () => ({ PreUp: "", PreDown: "", PostUp: "", PostDown: "" }),
    },
  },
  emits: [
    "selectField",
    "update:scriptValue",
    "toggleManual",
    "deselectField",
  ],
  methods: {
    onScriptInput(field, event) {
      this.$emit("update:scriptValue", { field, value: event.target.value });
    },
  },
};
</script>

<template>
  <div class="accordion" id="newConfigurationOptionalAccordion">
    <div class="border-primary-subtle accordion-item">
      <h2 class="accordion-header">
        <button
          class="accordion-button"
          type="button"
          data-bs-toggle="collapse"
          data-bs-target="#newConfigurationOptionalAccordionCollapse"
        >
          <LocaleText t="IPTables Settings"></LocaleText>
        </button>
      </h2>

      <div
        id="newConfigurationOptionalAccordionCollapse"
        class="accordion-collapse"
        data-bs-parent="#newConfigurationOptionalAccordion"
      >
        <div class="accordion-body">
          <!-- Manual IPTables Toggle -->
          <div class="mb-4">
            <div
              class="alert p-2"
              :class="isManualIPTables ? 'alert-warning' : 'alert-secondary'"
            >
              <div
                class="form-check form-switch d-flex align-items-center gap-3"
              >
                <input
                  class="form-check-input me-2"
                  type="checkbox"
                  role="switch"
                  id="manualIPTablesToggle"
                  :checked="isManualIPTables"
                  @change="$emit('toggleManual')"
                />
                <label
                  class="form-check-label mb-0"
                  for="manualIPTablesToggle"
                >
                  <LocaleText
                    t="Manual Edit Mode"
                    v-if="isManualIPTables"
                  ></LocaleText>
                  <LocaleText
                    t="Enable Manual IPTables Scripts Editing"
                    v-else
                  ></LocaleText>
                </label>
                <i
                  class="bi ms-2"
                  :class="
                    isManualIPTables
                      ? 'bi-exclamation-triangle-fill'
                      : 'bi-exclamation-triangle-fill'
                  "
                ></i>
              </div>
            </div>
          </div>

          <!-- Controls Section -->
          <div class="d-flex flex-column gap-3 mb-4">
            <!-- Script Type Buttons -->
            <div class="d-flex gap-2 flex-wrap">
              <a
                v-for="field in ['PreUp', 'PreDown', 'PostUp', 'PostDown']"
                :key="field"
                class="btn bg-primary-subtle border-primary-subtle"
                :class="
                  selectedField === field
                    ? 'btn-primary'
                    : 'text-muted btn-outline-secondary'
                "
                @click.prevent="$emit('selectField', field)"
                href="#"
                role="button"
              >
                {{ field }}
              </a>
            </div>

            <!-- Unsaved Changes Badge -->
            <div v-if="hasUnsavedChanges" class="d-flex justify-content-end">
              <span class="badge bg-warning">
                <i class="bi bi-exclamation-triangle me-1"></i>
                Unsaved Changes
              </span>
            </div>
          </div>

          <!-- Editor Section -->
          <div v-if="selectedField" class="card rounded-3 shadow">
            <div
              class="card-header d-flex align-items-center justify-content-between"
            >
              <span>{{ selectedField }}</span>
              <button
                class="btn btn-sm btn-warning"
                @click.prevent="$emit('deselectField')"
              >
                <i class="bi bi-x-lg"></i>
              </button>
            </div>
            <div class="script-box p-0 text-primary-emphasis">
              <textarea
                :id="selectedField.toLowerCase()"
                :value="scriptValues[selectedField] || ''"
                @input="onScriptInput(selectedField, $event)"
                class="form-control script-box-active border-0 form-control-sm font-monospace resizable-textarea"
                :placeholder="`Enter ${selectedField} commands...`"
                rows="12"
                spellcheck="false"
                :disabled="loading"
              ></textarea>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.resizable-textarea {
  resize: vertical;
  overflow-y: auto;
  overflow-x: auto;
  min-height: 150px;
  max-height: 500px;
  width: 100%;
  border-radius: 0 0 0.5rem 0.5rem;
}

/* Scrollbar styling */
.resizable-textarea::-webkit-scrollbar {
  width: 8px;
  height: 8px;
}

.resizable-textarea::-webkit-scrollbar-track {
  background: #f1f1f1;
}

.resizable-textarea::-webkit-scrollbar-thumb {
  background: #888;
  border-radius: 4px;
}

.resizable-textarea::-webkit-scrollbar-thumb:hover {
  background: #555;
}
</style>
