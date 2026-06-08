<script>
import LocaleText from "@/components/text/localeText.vue";

export default {
  name: "NavUserMenu",
  components: { LocaleText },
  props: {
    version: { type: String, default: "" },
    updateAvailable: { type: Boolean, default: false },
  },
  emits: ["signOut", "openChangelog"],
};
</script>

<template>
  <div>
    <ul class="nav flex-column px-2 mb-3">
      <li class="nav-item">
        <a
          class="nav-link text-danger rounded-3 sign-out-link"
          @click="$emit('signOut')"
          role="button"
        >
          <i class="bi bi-box-arrow-left me-2"></i>
          <LocaleText t="Sign Out"></LocaleText>
        </a>
      </li>
      <li class="nav-item mt-4">
        <div class="d-flex align-items-center justify-content-center">
          <div class="d-flex flex-column">
            <small
              class="version-link"
              @click="$emit('openChangelog')"
              title="View Changelog"
            >
              <strong>{{ version }}</strong>
            </small>
            <small
              v-if="updateAvailable"
              class="text-warning text-center mt-1"
              style="font-size: 0.7rem"
            >
              Update Available
            </small>
          </div>
        </div>
      </li>
    </ul>
  </div>
</template>

<style scoped>
.sign-out-link {
  font-weight: bold;
}

.version-link {
  cursor: pointer;
  transition: color 0.2s ease-in-out;
  color: #4a4a4a;
}

.version-link:hover {
  color: white !important;
}
</style>
