<script>
import { WireguardConfigurationsStore } from "@/stores/WireguardConfigurationsStore.js";
import { DashboardConfigurationStore } from "@/stores/DashboardConfigurationStore.js";
import { fetchGet } from "@/utilities/fetch.js";
import { API } from "@/utilities/apiRoutes.js";
import { GetLocale } from "@/utilities/locale.js";
import ChangelogModal from "@/components/changelogModal.vue";
import NavBrand from "@/components/navbar/NavBrand.vue";
import NavLinks from "@/components/navbar/NavLinks.vue";
import NavUserMenu from "@/components/navbar/NavUserMenu.vue";

export default {
  name: "navbar",
  components: { ChangelogModal, NavBrand, NavLinks, NavUserMenu },
  setup() {
    const wireguardConfigurationsStore = WireguardConfigurationsStore();
    const dashboardConfigurationStore = DashboardConfigurationStore();
    return { wireguardConfigurationsStore, dashboardConfigurationStore };
  },
  data() {
    return {
      updateAvailable: false,
      updateMessage: "Checking for update...",
      updateUrl: "",
      showChangelogModal: false,
      configurationsCollapsed: false,
      toolsCollapsed: false,
      showProtocolBadges: false,
    };
  },
  computed: {
    getActiveCrossServer() {
      if (this.dashboardConfigurationStore.ActiveServerConfiguration) {
        return new URL(
          this.dashboardConfigurationStore.CrossServerConfiguration.ServerList[
            this.dashboardConfigurationStore.ActiveServerConfiguration
          ].host
        );
      }
      return undefined;
    },
  },
  mounted() {
    this.updateMessage = "Update check will run after configurations load";
    this.updateCheckHandler = () => {
      this.checkForUpdates();
    };
    window.addEventListener("triggerUpdateCheck", this.updateCheckHandler);
  },
  beforeUnmount() {
    if (this.updateCheckHandler) {
      window.removeEventListener("triggerUpdateCheck", this.updateCheckHandler);
    }
  },
  methods: {
    checkForUpdates() {
      const timeoutId = setTimeout(() => {
        this.updateMessage = "Update check timed out";
      }, 10000);

      fetchGet(
        API.getDashboardUpdate,
        {},
        (res) => {
          clearTimeout(timeoutId);
          if (res.status) {
            if (res.data && res.message && res.message.toLowerCase().includes("update")) {
              this.updateAvailable = true;
              if (typeof res.data === "object" && res.data.url) {
                this.updateUrl = res.data.url;
              } else {
                this.updateUrl = res.data;
              }
            } else {
              this.updateAvailable = false;
            }
            this.updateMessage = res.message;
          } else {
            this.updateMessage = res.message || GetLocale("Failed to check available update");
            if (res.message && res.message.includes("Update check started")) {
              setTimeout(() => {
                this.checkForUpdates();
              }, 3000);
            }
          }
        }
      ).catch((error) => {
        clearTimeout(timeoutId);
        this.updateMessage = GetLocale("Update check failed");
      });
    },
    refreshUpdateCheck() {
      this.updateMessage = "Checking for updates...";
      this.checkForUpdates();
    },
    openChangelogModal() {
      this.showChangelogModal = true;
    },
    closeChangelogModal() {
      this.showChangelogModal = false;
    },
    toggleConfigurations() {
      this.configurationsCollapsed = !this.configurationsCollapsed;
    },
    toggleTools() {
      this.toolsCollapsed = !this.toolsCollapsed;
    },
    toggleProtocolBadges() {
      this.showProtocolBadges = !this.showProtocolBadges;
    },
  },
};
</script>

<template>
  <div
    class="col-12 col-lg-2 d-md-block p-2 navbar-container"
    :class="{ active: dashboardConfigurationStore.ShowNavBar }"
    :data-bs-theme="dashboardConfigurationStore.Configuration.Server.dashboard_theme"
  >
    <nav
      id="sidebarMenu"
      class="bg-body-tertiary sidebar border h-100 rounded-3 shadow overflow-y-scroll"
    >
      <div class="sidebar-sticky">
        <NavBrand :active-cross-server="getActiveCrossServer" />

        <NavLinks
          :configurations="wireguardConfigurationsStore.Configurations"
          :configurations-collapsed="configurationsCollapsed"
          :tools-collapsed="toolsCollapsed"
          :show-protocol-badges="showProtocolBadges"
          @toggle-configurations="toggleConfigurations"
          @toggle-tools="toggleTools"
          @toggle-protocol-badges="toggleProtocolBadges"
          @open-changelog="openChangelogModal"
        />

        <hr class="text-body" />

        <NavUserMenu
          :version="dashboardConfigurationStore.Configuration.Server.version"
          :update-available="updateAvailable"
          @sign-out="dashboardConfigurationStore.signOut()"
          @open-changelog="openChangelogModal"
        />
      </div>
    </nav>

    <ChangelogModal v-if="showChangelogModal" @close="closeChangelogModal" />
  </div>
</template>

<style scoped>
/* Tablet responsive adjustments */
@media screen and (min-width: 768px) and (max-width: 991px) {
  .navbar-container {
    flex: 0 0 25%;
    max-width: 25%;
    padding: 0.5rem;
  }
  .sidebar {
    height: calc(100vh - 1rem);
    max-height: calc(100vh - 1rem);
    overflow-y: auto;
    overflow-x: hidden;
  }
  .sidebar-sticky {
    padding-bottom: 1rem;
  }
  .nav-link {
    padding: 0.5rem 0.75rem;
    font-size: 0.9rem;
  }
}

/* Large screens */
@media screen and (min-width: 992px) {
  .sidebar {
    height: calc(100vh - 1rem);
    max-height: calc(100vh - 1rem);
    overflow-y: auto;
    overflow-x: hidden;
  }
  .sidebar-sticky {
    padding-bottom: 1rem;
  }
}

@media screen and (max-width: 768px) {
  .navbar-container {
    position: absolute;
    z-index: 1000;
    animation-duration: 0.4s;
    animation-fill-mode: both;
    display: none;
    animation-timing-function: cubic-bezier(0.82, 0.58, 0.17, 0.9);
  }
  .navbar-container.active {
    animation-direction: normal;
    display: block !important;
    animation-name: zoomInFade;
  }
}

@supports (height: 100dvh) {
  @media screen and (max-width: 768px) {
    .navbar-container {
      height: calc(100dvh - 50px);
    }
  }
}

@keyframes zoomInFade {
  0% {
    opacity: 0;
    transform: translateY(60px);
    filter: blur(3px);
  }
  100% {
    opacity: 1;
    transform: translateY(0px);
    filter: blur(0px);
  }
}

/* Landscape orientation adjustments */
@media screen and (max-height: 500px) and (orientation: landscape) {
  .sidebar {
    height: calc(100vh - 0.5rem);
    max-height: calc(100vh - 0.5rem);
  }
}
</style>
