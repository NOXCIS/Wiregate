<script>
import LocaleText from "@/components/text/localeText.vue";
import ProtocolBadge from "@/components/protocolBadge.vue";

export default {
  name: "NavLinks",
  components: { LocaleText, ProtocolBadge },
  props: {
    configurations: { type: Array, default: () => [] },
    configurationsCollapsed: { type: Boolean, default: false },
    toolsCollapsed: { type: Boolean, default: false },
    showProtocolBadges: { type: Boolean, default: false },
  },
  emits: [
    "toggleConfigurations",
    "toggleTools",
    "toggleProtocolBadges",
    "openChangelog",
  ],
};
</script>

<template>
  <div>
    <!-- Main Nav Links -->
    <ul class="nav flex-column px-2 mt-2">
      <li class="nav-item">
        <RouterLink class="nav-link rounded-3" to="/" exact-active-class="active">
          <i class="bi bi-house me-2"></i>
          <LocaleText t="Home"></LocaleText>
        </RouterLink>
      </li>
      <li class="nav-item">
        <RouterLink class="nav-link rounded-3" to="/settings" exact-active-class="active">
          <i class="bi bi-gear me-2"></i>
          <LocaleText t="Settings"></LocaleText>
        </RouterLink>
      </li>
    </ul>

    <hr class="text-body" />

    <!-- Configurations Section -->
    <div class="sidebar-section">
      <div
        class="sidebar-heading px-3 mt-4 mb-3 text-muted d-flex align-items-center justify-content-between"
        @click="$emit('toggleConfigurations')"
        role="button"
      >
        <div class="d-flex align-items-center">
          <i class="bi bi-body-text me-2"></i>
          <LocaleText t="Configurations"></LocaleText>
        </div>
        <div class="d-flex align-items-center">
          <button
            class="btn btn-sm btn-outline-secondary protocol-toggle me-2"
            @click.stop="$emit('toggleProtocolBadges')"
            :title="showProtocolBadges ? 'Hide Protocol Badges' : 'Show Protocol Badges'"
          >
            <i
              class="bi"
              :class="showProtocolBadges ? 'bi-eye' : 'bi-eye-slash'"
            ></i>
          </button>
          <i
            class="bi"
            :class="configurationsCollapsed ? 'bi-chevron-right' : 'bi-chevron-down'"
          ></i>
        </div>
      </div>
      <div class="collapse" :class="{ show: !configurationsCollapsed }">
        <ul class="nav flex-column px-2">
          <li class="nav-item mb-2">
            <RouterLink to="/new_configuration" class="nav-link rounded-3" active-class="active">
              <i class="bi bi-plus-circle me-2"></i>
              <LocaleText t="New Configuration"></LocaleText>
            </RouterLink>
          </li>
          <li class="nav-item" v-for="c in configurations" :key="c.Name">
            <RouterLink
              :to="'/configuration/' + c.Name + '/peers'"
              class="nav-link nav-conf-link rounded-3"
              active-class="active"
            >
              <span class="dot me-2" :class="{ active: c.Status }"></span>
              <div class="d-flex align-items-center">
                <span class="configuration-name">{{ c.Name }}</span>
                <ProtocolBadge
                  v-if="showProtocolBadges"
                  :protocol="c.Protocol"
                  :hasTor="c.HasTor"
                  :mini="true"
                  class="protocol-badge-small ms-2"
                ></ProtocolBadge>
              </div>
            </RouterLink>
          </li>
        </ul>
      </div>
    </div>

    <hr class="text-body" />

    <!-- Tools Section -->
    <div class="sidebar-section">
      <div
        class="sidebar-heading px-3 mt-4 mb-3 text-muted d-flex align-items-center justify-content-between"
        @click="$emit('toggleTools')"
        role="button"
      >
        <div class="d-flex align-items-center">
          <i class="bi bi-tools me-2"></i>
          <LocaleText t="Tools"></LocaleText>
        </div>
        <i
          class="bi"
          :class="toolsCollapsed ? 'bi-chevron-right' : 'bi-chevron-down'"
        ></i>
      </div>
      <div class="collapse" :class="{ show: !toolsCollapsed }">
        <ul class="nav flex-column px-2">
          <li class="nav-item mb-2">
            <RouterLink to="/system_status" class="nav-link rounded-3" active-class="active">
              <i class="bi bi-pc-display me-2"></i>
              <LocaleText t="System Status"></LocaleText>
            </RouterLink>
          </li>
          <li class="nav-item mb-2">
            <RouterLink to="/tor-configuration" class="nav-link rounded-3" active-class="active">
              <i class="bi tor-logo me-2"></i>
              <LocaleText t="Tor Configuration"></LocaleText>
            </RouterLink>
          </li>
          <li class="nav-item mb-2">
            <RouterLink to="/tcp-tunnel" class="nav-link rounded-3" active-class="active">
              <i class="bi bi-ethernet me-2 tcp-tunnel-icon"></i>
              <LocaleText t="TCP Tunnel"></LocaleText>
            </RouterLink>
          </li>
          <li class="nav-item mb-2">
            <RouterLink to="/ping" class="nav-link rounded-3" active-class="active">
              <i class="bi bi-broadcast me-2 icon-broadcast"></i>
              <LocaleText t="Ping"></LocaleText>
            </RouterLink>
          </li>
          <li class="nav-item mb-2">
            <RouterLink to="/traceroute" class="nav-link rounded-3" active-class="active">
              <i class="bi bi-diagram-2 me-2 icon-diagram"></i>
              <LocaleText t="Traceroute"></LocaleText>
            </RouterLink>
          </li>
          <li class="nav-item mb-2">
            <RouterLink to="/restore_configuration" class="nav-link rounded-3" active-class="active">
              <i class="bi bi-cloud-upload me-2 icon-cloud-upload"></i>
              <LocaleText t="Upload & Restore"></LocaleText>
            </RouterLink>
          </li>
          <li class="nav-item mb-2">
            <RouterLink to="/mesh_network" class="nav-link rounded-3" active-class="active">
              <i class="bi bi-diagram-3 me-2"></i>
              <LocaleText t="Mesh Networks"></LocaleText>
            </RouterLink>
          </li>
          <li class="nav-item mb-2">
            <a class="nav-link rounded-3" @click="$emit('openChangelog')" role="button">
              <i class="bi bi-journal-text me-2"></i>
              <LocaleText t="Changelog"></LocaleText>
            </a>
          </li>
        </ul>
      </div>
    </div>
  </div>
</template>

<style scoped>
.nav-link.active {
  background-color: #000000 !important;
  border: 1px solid #ffffff !important;
  color: white !important;
  font-weight: 500;
}

.sidebar-heading {
  font-size: 0.7rem;
  font-weight: 100;
}

.icon-broadcast {
  font-size: 1.3em;
}

.icon-diagram {
  font-size: 1.4em;
}

.icon-cloud-upload {
  font-size: 1.3em;
}

/* Collapsible sidebar sections */
.sidebar-section {
  margin-bottom: 0.5rem;
}

.sidebar-section .sidebar-heading {
  cursor: pointer;
  transition: all 0.2s ease-in-out;
  border-radius: 0.375rem;
  margin-bottom: 0.5rem !important;
  padding: 0.5rem 0.75rem !important;
}

.sidebar-section .sidebar-heading:hover {
  background-color: rgba(255, 255, 255, 0.1);
}

.sidebar-section .collapse {
  transition: all 0.3s ease-in-out;
}

.sidebar-section .collapse.show {
  display: block;
}

.sidebar-section .bi-chevron-right,
.sidebar-section .bi-chevron-down {
  transition: transform 0.2s ease-in-out;
  font-size: 0.8rem;
}

/* Configuration list styling */
.nav-conf-link {
  padding: 0.75rem !important;
  display: flex;
  align-items: center;
}

.configuration-name {
  font-weight: 500;
  font-size: 0.9rem;
  line-height: 1.2;
  flex: 1;
}

.nav-conf-link .d-flex {
  align-items: center;
}

.nav-conf-link .dot {
  margin-left: 0 !important;
  margin-right: 0.5rem !important;
  flex-shrink: 0;
}

/* Protocol badge styling */
.protocol-badge-small {
  font-size: 0.5rem !important;
  padding: 0.15rem 0.3rem !important;
  line-height: 1;
  flex-shrink: 0;
}

.protocol-badge-small .badge {
  font-size: 0.5rem !important;
  padding: 0.15rem 0.3rem !important;
  line-height: 1;
}

/* Protocol toggle button styling */
.protocol-toggle {
  padding: 0.2rem 0.4rem !important;
  font-size: 0.7rem !important;
  border: 1px solid rgba(255, 255, 255, 0.3) !important;
  background-color: transparent !important;
  color: rgba(255, 255, 255, 0.7) !important;
  transition: all 0.2s ease-in-out;
}

.protocol-toggle:hover {
  background-color: rgba(255, 255, 255, 0.1) !important;
  border-color: rgba(255, 255, 255, 0.5) !important;
  color: white !important;
}

/* TCP Tunnel icon theme-aware styling */
.tcp-tunnel-icon {
  color: white;
}

/* Browser fallbacks for data-bs-theme */
[data-bs-theme="light"] .nav-link.active {
  background-color: #ffffff !important;
  border: 1px solid #000000 !important;
  color: #000000 !important;
}

[data-bs-theme="light"] .sidebar-section .sidebar-heading:hover {
  background-color: rgba(0, 0, 0, 0.1);
}

[data-bs-theme="light"] .protocol-toggle {
  border: 1px solid rgba(0, 0, 0, 0.3) !important;
  color: rgba(0, 0, 0, 0.7) !important;
}

[data-bs-theme="light"] .protocol-toggle:hover {
  background-color: rgba(0, 0, 0, 0.1) !important;
  border-color: rgba(0, 0, 0, 0.5) !important;
  color: #000000 !important;
}

[data-bs-theme="light"] .tcp-tunnel-icon {
  color: #000000;
}

/* Responsive adjustments */
@media screen and (max-width: 768px) {
  .nav-conf-link {
    padding: 0.5rem !important;
  }
  .configuration-name {
    font-size: 0.85rem;
  }
  .protocol-badge-small {
    font-size: 0.45rem !important;
    padding: 0.1rem 0.25rem !important;
    margin-left: 0.25rem !important;
  }
}

@media screen and (min-width: 769px) and (max-width: 991px) {
  .nav-conf-link {
    padding: 0.6rem 0.75rem !important;
  }
  .configuration-name {
    font-size: 0.85rem;
  }
  .protocol-badge-small {
    font-size: 0.5rem !important;
    padding: 0.12rem 0.3rem !important;
    margin-left: 0.25rem !important;
  }
}

@media screen and (min-height: 500px) and (max-height: 600px) {
  .sidebar-heading {
    margin-top: 0.5rem !important;
    margin-bottom: 0.25rem !important;
  }
  .nav-link {
    padding: 0.4rem 0.75rem;
  }
}
</style>
