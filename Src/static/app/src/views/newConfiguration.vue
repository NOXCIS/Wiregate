<script>
import { parse } from "cidr-tools";
import "@/utilities/wireguard.js";
import { WireguardConfigurationsStore } from "@/stores/WireguardConfigurationsStore.js";
import { fetchPost, fetchGet } from "@/utilities/fetch.js";
import { API } from "@/utilities/apiRoutes.js";
import LocaleText from "@/components/text/localeText.vue";
import {
  generateTorIPTables,
  generateTorIPTablesTeardown,
  generatePlainIPTables,
  generatePlainIPTablesTeardown,
  generateBlankIPTables,
} from "@/utilities/iptablesConfig.js";
import { parseInterface } from "@/utilities/parseConfigurationFile.js";
import { DashboardConfigurationStore } from "@/stores/DashboardConfigurationStore.js";
import ConfigurationForm from "@/components/configurationComponents/newConfiguration/ConfigurationForm.vue";
import AdvancedSettings from "@/components/configurationComponents/newConfiguration/AdvancedSettings.vue";
import IpTablesScripts from "@/components/configurationComponents/newConfiguration/IpTablesScripts.vue";

export default {
  name: "newConfiguration",
  components: { LocaleText, ConfigurationForm, AdvancedSettings, IpTablesScripts },
  setup() {
    const store = WireguardConfigurationsStore();
    const dashboardStore = DashboardConfigurationStore();
    return { store, dashboardStore };
  },
  data() {
    return {
      isAWGOpen: false,
      selectedField: null,
      torEnabled: false,
      isManualIPTables: false,
      newConfiguration: {
        ConfigurationName: "",
        Address: "",
        ListenPort: "",
        PrivateKey: "",
        PublicKey: "",
        PresharedKey: "",
        iptablesEnabled: false,
        PreUp: "",
        PreDown: "",
        PostUp: "",
        PostDown: "",
        Jc: "",
        Jmin: "",
        Jmax: "",
        S1: "",
        S2: "",
        H1: "",
        H2: "",
        H3: "",
        H4: "",
        I1: "",
        I2: "",
        I3: "",
        I4: "",
        I5: "",
        Protocol: "wg",
        autoGenerateCPS: true,
      },
      previousIPTables: {
        PreUp: "",
        PreDown: "",
        PostUp: "",
        PostDown: "",
      },
      hasUnsavedChanges: false,
      descriptions: {
        Jc: "Defines the number of junk packets to send before the handshake (1-128). Recommended range: 3-10.",
        Jmin: "Specifies the minimum size of the junk packet payload in bytes (0-1280).",
        Jmax: "Specifies the maximum size of the junk packet payload in bytes (0-1280). Jmin must be less than Jmax.",
        S1: "Defines how many bytes of junk data are placed before the actual WireGuard data in the handshake initiation (15-150).",
        S2: "Defines how many bytes of junk data are placed before the actual WireGuard data in the handshake response (15-150). S1 + 56 must not equal S2.",
        H1: "Custom type for Handshake Initiation. Must be unique and between 5 and 2147483647.",
        H2: "Custom type for Handshake Response. Must be unique and between 5 and 2147483647.",
        H3: "Custom type for another WireGuard message. Must be unique and between 5 and 2147483647.",
        H4: "Custom type for yet another WireGuard message. Must be unique and between 5 and 2147483647.",
        I1: 'Primary CPS packet for QUIC obfuscation. Auto-generates QUIC-style large hex blob. Tags: <b 0xHEX> (binary), <c> (counter), <t> (timestamp), <r N> (random), <rc N> (ASCII), <rd N> (digits).',
        I2: 'Secondary CPS packet. Auto-generates HTTP GET-like pattern. Available tags: <b 0xHEX>, <c>, <t>, <r N>, <rc N>, <rd N>.',
        I3: 'Tertiary CPS packet. Auto-generates DNS query-like pattern. Available tags: <b 0xHEX>, <c>, <t>, <r N>, <rc N>, <rd N>.',
        I4: 'Quaternary CPS packet. Auto-generates JSON-like pattern. Available tags: <b 0xHEX>, <c>, <t>, <r N>, <rc N>, <rd N>.',
        I5: 'Fifth CPS packet. Auto-generates HTTP Response-like pattern. Available tags: <b 0xHEX>, <c>, <t>, <r N>, <rc N>, <rd N>.',
      },
      numberOfAvailableIPs: "0",
      error: false,
      errorMessage: "",
      success: false,
      loading: false,
    };
  },
  async created() {
    this.wireguardGenerateKeypair();
    await this.generateRandomValues();

    if (!this.newConfiguration.PostUp && !this.newConfiguration.PreDown) {
      this.newConfiguration.PostUp = generatePlainIPTables(this.newConfiguration);
      this.newConfiguration.PreDown = generatePlainIPTablesTeardown(this.newConfiguration);
      this.newConfiguration.PreUp = generateBlankIPTables(this.newConfiguration);
      this.newConfiguration.PostDown = generateBlankIPTables(this.newConfiguration);
    }
  },
  methods: {
    wireguardGenerateKeypair() {
      const wg = window.wireguard.generateKeypair();
      this.newConfiguration.PrivateKey = wg.privateKey;
      this.newConfiguration.PublicKey = wg.publicKey;
      this.newConfiguration.PresharedKey = wg.presharedKey;
    },
    async generateRandomValues() {
      this.newConfiguration.Jc = this.secureRandomInt(3, 10);
      this.newConfiguration.Jmin = this.secureRandomInt(50, 500);
      this.newConfiguration.Jmax = this.secureRandomInt(this.newConfiguration.Jmin + 1, 1000);

      do {
        this.newConfiguration.S1 = this.secureRandomInt(15, 150);
      } while (this.newConfiguration.S1 + 56 === this.newConfiguration.S2);

      do {
        this.newConfiguration.S2 = this.secureRandomInt(15, 150);
      } while (this.newConfiguration.S1 + 56 === this.newConfiguration.S2);

      let hValues = new Set();
      while (hValues.size < 4) {
        hValues.add(this.secureRandomInt(5, 2147483647));
      }
      [this.newConfiguration.H1, this.newConfiguration.H2, this.newConfiguration.H3, this.newConfiguration.H4] = [...hValues];

      if (this.newConfiguration.autoGenerateCPS) {
        await this.generateCPSPackets();
      }
    },

    async generateCPSPackets() {
      const randomHexBytes = (count) => {
        const bytes = new Uint8Array(count);
        window.crypto.getRandomValues(bytes);
        return Array.from(bytes)
          .map((b) => b.toString(16).padStart(2, "0"))
          .join("");
      };

      const tryGetLibraryPattern = async (protocol) => {
        try {
          const data = await fetchGet(API.cpsPatterns(protocol));
          if (data && data.status && data.data && data.data.cps_pattern) {
            return data.data.cps_pattern;
          }
        } catch (e) {
          // Fallback
        }
        return null;
      };

      const randomizePattern = (pattern) => {
        if (!pattern) return pattern;
        const fullHexMatch = pattern.trim().match(/^<b\s+0x([0-9a-fA-F]+)>$/);
        if (fullHexMatch) {
          const hexString = fullHexMatch[1];
          const hexArray = hexString.split("");
          const numChanges = Math.max(1, Math.floor(hexArray.length * this.secureRandomInt(5, 15) / 100));
          const positions = new Set();
          while (positions.size < numChanges) {
            positions.add(this.secureRandomInt(0, hexArray.length - 1));
          }
          positions.forEach((pos) => {
            hexArray[pos] = this.secureRandomInt(0, 15).toString(16);
          });
          return `<b 0x${hexArray.join("")}>`;
        }
        return pattern
          .replace(/<r\s+(\d+)>/g, (match, len) => {
            const originalLen = parseInt(len);
            const variation = this.secureRandomInt(Math.max(1, Math.floor(originalLen * 0.75)), Math.min(1000, Math.floor(originalLen * 1.25)));
            return `<r ${variation}>`;
          })
          .replace(/<rc\s+(\d+)>/g, (match, len) => {
            const originalLen = parseInt(len);
            const variation = this.secureRandomInt(Math.max(1, Math.floor(originalLen * 0.75)), Math.min(1000, Math.floor(originalLen * 1.25)));
            return `<rc ${variation}>`;
          })
          .replace(/<rd\s+(\d+)>/g, (match, len) => {
            const originalLen = parseInt(len);
            const variation = this.secureRandomInt(Math.max(1, Math.floor(originalLen * 0.75)), Math.min(1000, Math.floor(originalLen * 1.25)));
            return `<rd ${variation}>`;
          });
      };

      let i1Pattern = await tryGetLibraryPattern("quic");
      this.newConfiguration.I1 = i1Pattern ? randomizePattern(i1Pattern) : "";
      let i2Pattern = await tryGetLibraryPattern("http_get");
      this.newConfiguration.I2 = i2Pattern ? randomizePattern(i2Pattern) : "";
      let i3Pattern = await tryGetLibraryPattern("dns");
      this.newConfiguration.I3 = i3Pattern ? randomizePattern(i3Pattern) : "";
      let i4Pattern = await tryGetLibraryPattern("json");
      this.newConfiguration.I4 = i4Pattern ? randomizePattern(i4Pattern) : "";
      let i5Pattern = await tryGetLibraryPattern("http_response");
      this.newConfiguration.I5 = i5Pattern ? randomizePattern(i5Pattern) : "";
    },

    secureRandomInt(min, max) {
      if (min > max) {
        throw new Error("min must be less than or equal to max");
      }
      min = Math.floor(min);
      max = Math.floor(max);
      const range = max - min + 1;
      const maxRandomValue = 0xffffffff;
      const threshold = maxRandomValue - (maxRandomValue % range);
      let randomValue;
      let attempts = 0;
      const maxAttempts = 100;
      do {
        const randomBytes = new Uint8Array(4);
        window.crypto.getRandomValues(randomBytes);
        randomValue =
          randomBytes[0] * 0x1000000 +
          randomBytes[1] * 0x10000 +
          randomBytes[2] * 0x100 +
          randomBytes[3];
        randomValue = randomValue >>> 0;
        attempts++;
        if (attempts > maxAttempts) {
          return min + Math.floor(Math.random() * range);
        }
      } while (randomValue >= threshold);
      const result = min + (randomValue % range);
      return Math.max(min, Math.min(max, result));
    },

    validateHValues() {
      let hValues = [
        this.newConfiguration.H1,
        this.newConfiguration.H2,
        this.newConfiguration.H3,
        this.newConfiguration.H4,
      ];
      let uniqueHValues = new Set(hValues.filter((v) => v !== "" && v >= 5 && v <= 2147483647));
      let isValid = hValues.length === uniqueHValues.size && uniqueHValues.size === 4;

      hValues.forEach((value, index) => {
        const ele = document.querySelector(`#H${index + 1}`);
        if (!ele) return;
        ele.classList.remove("is-invalid", "is-valid");
        if (value === "" || !isValid || value < 5 || value > 2147483647) {
          ele.classList.add("is-invalid");
        } else {
          ele.classList.add("is-valid");
        }
      });
    },

    validateListenPort(event) {
      const value = event.target.value;
      const ele = event.target;
      ele.classList.remove("is-invalid", "is-valid");
      if (value === "" || value < 0 || value > 65353 || !Number.isInteger(+value)) {
        ele.classList.add("is-invalid");
      } else {
        ele.classList.add("is-valid");
      }
    },

    toggleIPTables() {
      if (this.isManualIPTables) {
        this.dashboardStore.newMessage(
          "WireGate",
          "Manual IPTables scripts are enabled. Disable manual mode to use automated scripts.",
          "warning"
        );
        return;
      }
      this.previousIPTables = {
        PreUp: this.newConfiguration.PreUp,
        PostDown: this.newConfiguration.PostDown,
        PostUp: this.newConfiguration.PostUp,
        PreDown: this.newConfiguration.PreDown,
      };
      this.torEnabled = !this.torEnabled;
      this.updateIPTablesScripts();
      this.hasUnsavedChanges = true;
    },

    updateIPTablesScripts() {
      const previousScripts = {
        PreUp: this.newConfiguration.PreUp,
        PostDown: this.newConfiguration.PostDown,
        PostUp: this.newConfiguration.PostUp,
        PreDown: this.newConfiguration.PreDown,
      };
      if (this.torEnabled) {
        this.newConfiguration.PostUp = generateTorIPTables(this.newConfiguration);
        this.newConfiguration.PreDown = generateTorIPTablesTeardown(this.newConfiguration);
        this.newConfiguration.PreUp = generateBlankIPTables(this.newConfiguration);
        this.newConfiguration.PostDown = generateBlankIPTables(this.newConfiguration);
      } else {
        this.newConfiguration.PostUp = generatePlainIPTables(this.newConfiguration);
        this.newConfiguration.PreDown = generatePlainIPTablesTeardown(this.newConfiguration);
        this.newConfiguration.PreUp = generateBlankIPTables(this.newConfiguration);
        this.newConfiguration.PostDown = generateBlankIPTables(this.newConfiguration);
      }
      if (
        previousScripts.PreUp !== this.newConfiguration.PreUp ||
        previousScripts.PostDown !== this.newConfiguration.PostDown ||
        previousScripts.PostUp !== this.newConfiguration.PostUp ||
        previousScripts.PreDown !== this.newConfiguration.PreDown
      ) {
        this.hasUnsavedChanges = true;
      }
    },

    openFileUpload() {
      document.querySelector("#fileUpload").click();
    },

    readFile(e) {
      const file = e.target.files[0];
      if (!file) return false;
      const reader = new FileReader();
      reader.onload = (evt) => {
        const fileContent = evt.target.result;
        const parsedInterface = parseInterface(fileContent);
        if (parsedInterface) {
          this.newConfiguration = {
            ...this.newConfiguration,
            ConfigurationName: file.name.replace(".conf", ""),
            Protocol: parsedInterface.Protocol || "wg",
            PreUp: parsedInterface.PreUp || "",
            PostUp: parsedInterface.PostUp || "",
            PreDown: parsedInterface.PreDown || "",
            PostDown: parsedInterface.PostDown || "",
            Address: parsedInterface.Address || "",
            ListenPort: parsedInterface.ListenPort?.toString() || "",
            PrivateKey: parsedInterface.PrivateKey || "",
            PublicKey: parsedInterface.PublicKey || "",
            PresharedKey: parsedInterface.PresharedKey || "",
          };
          if (parsedInterface.Protocol === "awg") {
            this.isAWGOpen = true;
            const awgParams = ["Jc", "Jmin", "Jmax", "S1", "S2", "H1", "H2", "H3", "H4"];
            awgParams.forEach((param) => {
              this.newConfiguration[param] = parsedInterface[param] || "";
            });
          }
          const hasIptablesContent =
            parsedInterface.PreUp ||
            parsedInterface.PostUp ||
            parsedInterface.PreDown ||
            parsedInterface.PostDown;
          if (hasIptablesContent) {
            this.$nextTick(() => {
              const accordion = document.querySelector("#newConfigurationOptionalAccordionCollapse");
              if (accordion) {
                accordion.classList.add("show");
                const button = document.querySelector('[data-bs-target="#newConfigurationOptionalAccordionCollapse"]');
                if (button) {
                  button.classList.remove("collapsed");
                  button.setAttribute("aria-expanded", "true");
                }
                ["PreUp", "PostUp", "PreDown", "PostDown"].some((field) => {
                  if (parsedInterface[field]) {
                    this.selectedField = field;
                    return true;
                  }
                  return false;
                });
              }
            });
          }
          this.torEnabled = false;
          if (hasIptablesContent) {
            this.isManualIPTables = true;
          } else {
            this.isManualIPTables = false;
          }
          this.$nextTick(() => {
            ["ListenPort", "Address", "PrivateKey"].forEach((field) => {
              const input = document.querySelector(`#${field}`);
              if (input) {
                input.dispatchEvent(new Event("input"));
              }
            });
            if (this.newConfiguration.Protocol === "awg") {
              ["Jc", "Jmin", "Jmax", "S1", "S2", "H1", "H2", "H3", "H4"].forEach((field) => {
                const input = document.querySelector(`#${field}`);
                if (input) {
                  input.dispatchEvent(new Event("input"));
                }
              });
              this.validateHValues();
            }
            if (this.isManualIPTables) {
              ["PreUp", "PostUp", "PreDown", "PostDown"].forEach((field) => {
                const input = document.querySelector(`#${field}`);
                if (input) {
                  input.dispatchEvent(new Event("input"));
                }
              });
            }
          });
          this.dashboardStore.newMessage("WireGate", "Configuration file uploaded successfully", "success");
        } else {
          this.dashboardStore.newMessage("WireGate", "Failed to upload configuration file", "danger");
        }
      };
      reader.readAsText(file);
    },

    validateParameters() {
      this.resetValidation();
      let isValid = true;
      const configNameElement = document.querySelector("#ConfigurationName");
      if (configNameElement) {
        if (
          !this.newConfiguration.ConfigurationName ||
          !/^[a-zA-Z0-9_=+.-]{1,15}$/.test(this.newConfiguration.ConfigurationName) ||
          this.store.Configurations.find((x) => x.Name === this.newConfiguration.ConfigurationName)
        ) {
          configNameElement.classList.add("is-invalid");
          isValid = false;
        } else {
          configNameElement.classList.add("is-valid");
        }
      }
      const addressElement = document.querySelector("#Address");
      if (addressElement) {
        try {
          if (
            !this.newConfiguration.Address ||
            this.newConfiguration.Address.trim().split("/").filter((x) => x.length > 0).length !== 2
          ) {
            throw new Error();
          }
          parse(this.newConfiguration.Address);
          addressElement.classList.add("is-valid");
        } catch (e) {
          addressElement.classList.add("is-invalid");
          isValid = false;
        }
      }
      const portElement = document.querySelector("#ListenPort");
      if (portElement) {
        const port = this.newConfiguration.ListenPort;
        if (port === "" || port < 0 || port > 65353 || !Number.isInteger(+port)) {
          portElement.classList.add("is-invalid");
          isValid = false;
        } else {
          portElement.classList.add("is-valid");
        }
      }
      if (this.isManualIPTables) {
        ["PreUp", "PostUp", "PreDown", "PostDown"].forEach((field) => {
          const element = document.querySelector(`#${field}`);
          if (element) {
            if (!this.newConfiguration[field].trim()) {
              element.classList.add("is-invalid");
              isValid = false;
            } else {
              element.classList.add("is-valid");
            }
          }
        });
      }
      return isValid;
    },

    resetValidation() {
      const fields = ["ConfigurationName", "Address", "ListenPort", "PreUp", "PostUp", "PreDown", "PostDown"];
      fields.forEach((field) => {
        const element = document.querySelector(`#${field}`);
        if (element) {
          element.classList.remove("is-invalid", "is-valid");
        }
      });
      this.error = false;
      this.errorMessage = "";
    },

    async saveNewConfiguration() {
      if (this.validateParameters() && this.goodToSubmit) {
        this.loading = true;
        const apiData = this.prepareApiData();
        try {
          await fetchPost(API.addConfiguration, apiData, async (res) => {
            if (res.status) {
              this.success = true;
              await this.store.getConfigurations();
              this.$router.push(`/configuration/${this.newConfiguration.ConfigurationName}/peers`);
            } else {
              this.error = true;
              this.errorMessage = res.message;
              if (res.data) {
                const errorField = document.querySelector(`#${res.data}`);
                if (errorField) {
                  errorField.classList.remove("is-valid");
                  errorField.classList.add("is-invalid");
                  this.$nextTick(() => {
                    this.loading = false;
                    errorField.addEventListener(
                      "input",
                      () => {
                        errorField.classList.remove("is-invalid");
                        this.error = false;
                        this.errorMessage = "";
                      },
                      { once: true }
                    );
                  });
                }
              }
            }
          });
        } catch (error) {
          this.error = true;
          this.errorMessage = "An error occurred while saving the configuration. Please try again.";
          this.loading = false;
        }
        if (!this.success) {
          this.loading = false;
        }
      }
    },

    isAWGParamValid(param) {
      const value = this.newConfiguration[param];
      if (!value && value !== 0) return false;
      switch (param) {
        case "Jc":
          return value >= 1 && value <= 128 && Number.isInteger(+value);
        case "Jmin":
          return (
            value >= 0 &&
            value <= 1280 &&
            Number.isInteger(+value) &&
            (this.newConfiguration.Jmax === "" || +value < +this.newConfiguration.Jmax)
          );
        case "Jmax":
          return (
            value > 0 &&
            value <= 1280 &&
            Number.isInteger(+value) &&
            (this.newConfiguration.Jmin === "" || +value > +this.newConfiguration.Jmin)
          );
        case "S1":
          return (
            value >= 15 &&
            value <= 150 &&
            Number.isInteger(+value) &&
            (this.newConfiguration.S2 === "" || +value + 56 !== +this.newConfiguration.S2)
          );
        case "S2":
          return (
            value >= 15 &&
            value <= 150 &&
            Number.isInteger(+value) &&
            (this.newConfiguration.S1 === "" || +this.newConfiguration.S1 + 56 !== +value)
          );
        case "H1":
        case "H2":
        case "H3":
        case "H4":
          const hValues = [
            this.newConfiguration.H1,
            this.newConfiguration.H2,
            this.newConfiguration.H3,
            this.newConfiguration.H4,
          ].filter((v) => v !== "" && v >= 5 && v <= 2147483647);
          return (
            value >= 5 &&
            value <= 2147483647 &&
            Number.isInteger(+value) &&
            new Set(hValues).size === hValues.length
          );
        default:
          return false;
      }
    },

    isAWGParamInvalid(param) {
      const value = this.newConfiguration[param];
      return value !== "" && !this.isAWGParamValid(param);
    },

    prepareApiData() {
      const {
        ConfigurationName,
        Address,
        ListenPort,
        PrivateKey,
        PublicKey,
        PresharedKey,
        PreUp,
        PreDown,
        PostUp,
        PostDown,
        Jc,
        Jmin,
        Jmax,
        S1,
        S2,
        H1,
        H2,
        H3,
        H4,
        Protocol,
      } = this.newConfiguration;

      let scripts = { PreUp, PreDown, PostUp, PostDown };

      if (!this.isManualIPTables) {
        scripts = this.torEnabled
          ? {
              PreUp: generateBlankIPTables(this.newConfiguration),
              PreDown: generateTorIPTablesTeardown(this.newConfiguration),
              PostUp: generateTorIPTables(this.newConfiguration),
              PostDown: generateBlankIPTables(this.newConfiguration),
            }
          : {
              PreUp: generateBlankIPTables(this.newConfiguration),
              PreDown: generatePlainIPTablesTeardown(this.newConfiguration),
              PostUp: generatePlainIPTables(this.newConfiguration),
              PostDown: generateBlankIPTables(this.newConfiguration),
            };
      }

      const apiData = {
        ConfigurationName,
        Address,
        ListenPort,
        PrivateKey,
        PublicKey,
        PresharedKey,
        PreUp: scripts.PreUp,
        PreDown: scripts.PreDown,
        PostUp: scripts.PostUp,
        PostDown: scripts.PostDown,
        Protocol,
      };

      if (Protocol === "awg") {
        Object.assign(apiData, {
          Jc,
          Jmin,
          Jmax,
          S1,
          S2,
          H1,
          H2,
          H3,
          H4,
          I1: this.newConfiguration.I1,
          I2: this.newConfiguration.I2,
          I3: this.newConfiguration.I3,
          I4: this.newConfiguration.I4,
          I5: this.newConfiguration.I5,
        });
      }
      return apiData;
    },

    // Event handlers for subcomponents
    onUpdateAWGField({ key, value }) {
      this.newConfiguration[key] = value;
    },
    onUpdateCPSField({ key, value }) {
      this.newConfiguration[key] = value;
    },
    onUpdateScriptValue({ field, value }) {
      this.newConfiguration[field] = value;
    },

    handleCPSToggle() {
      if (this.newConfiguration.autoGenerateCPS) {
        this.generateCPSPackets();
      } else {
        this.newConfiguration.I1 = "";
        this.newConfiguration.I2 = "";
        this.newConfiguration.I3 = "";
        this.newConfiguration.I4 = "";
        this.newConfiguration.I5 = "";
      }
    },

    isCPSParamInvalid(key) {
      const value = this.newConfiguration[key];
      if (!value || value === "") return false;
      return !this.validateCPSFormat(value);
    },

    isCPSParamValid(key) {
      const value = this.newConfiguration[key];
      if (!value || value === "") return false;
      return this.validateCPSFormat(value);
    },

    getCPSValidationClass(key) {
      const value = this.newConfiguration[key];
      if (!value || value === "") return {};
      if (typeof this.validateCPSFormat === "function") {
        const isValid = this.validateCPSFormat(value);
        return {
          "is-invalid": !isValid,
          "is-valid": isValid,
        };
      }
      return {};
    },

    validateCPSFormat(value) {
      if (!value || value === "") return true;
      const hexTag = /<b\s+0x[0-9a-fA-F]+>/g;
      const counterTag = /<c>/g;
      const timestampTag = /<t>/g;
      const randomTag = /<r\s+(\d+)>/g;
      const randomAsciiTag = /<rc\s+(\d+)>/g;
      const randomDigitTag = /<rd\s+(\d+)>/g;
      let testString = value;
      testString = testString.replace(hexTag, "");
      testString = testString.replace(counterTag, "");
      testString = testString.replace(timestampTag, "");
      testString = testString.replace(randomTag, "");
      testString = testString.replace(randomAsciiTag, "");
      testString = testString.replace(randomDigitTag, "");
      if (testString.trim() !== "") return false;
      const allLengthTags = [
        ...value.matchAll(/<r\s+(\d+)>/g),
        ...value.matchAll(/<rc\s+(\d+)>/g),
        ...value.matchAll(/<rd\s+(\d+)>/g),
      ];
      for (const match of allLengthTags) {
        const length = parseInt(match[1]);
        if (length <= 0 || length > 1000) return false;
      }
      return true;
    },

    handleManualIPTablesToggle() {
      if (this.isManualIPTables) {
        if (confirm("Enabling manual IPTables script management will prevent automatic script generation. Continue?")) {
          this.hasUnsavedChanges = true;
        } else {
          this.isManualIPTables = false;
        }
      } else {
        this.updateIPTablesScripts();
      }
    },
  },
  computed: {
    isConfigNameValid() {
      const name = this.newConfiguration.ConfigurationName;
      const isValidFormat = /^[a-zA-Z0-9_=+.-]{1,15}$/.test(name);
      const isUnique = !this.store.Configurations.find((x) => x.Name === name);
      return isValidFormat && isUnique;
    },
    isConfigNameInvalid() {
      return !this.isConfigNameValid;
    },
    isListenPortValid() {
      const port = this.newConfiguration.ListenPort;
      return port !== "" && port >= 1 && port <= 65353 && Number.isInteger(+port);
    },
    isListenPortInvalid() {
      return !this.isListenPortValid;
    },
    isAddressValid() {
      const address = this.newConfiguration.Address;
      try {
        if (!address || address.trim().split("/").filter((x) => x.length > 0).length !== 2) {
          return false;
        }
        parse(address);
        return true;
      } catch (e) {
        return false;
      }
    },
    isAddressInvalid() {
      return !this.isAddressValid;
    },
    goodToSubmit() {
      return (
        this.isConfigNameValid &&
        this.isListenPortValid &&
        this.isAddressValid &&
        [...document.querySelectorAll("input[required]")].every(
          (input) => !input.classList.contains("is-invalid")
        )
      );
    },
    cpsValidationClasses() {
      const classes = {};
      ["I1", "I2", "I3", "I4", "I5"].forEach((key) => {
        const value = this.newConfiguration[key];
        if (value && this.validateCPSFormat) {
          if (this.validateCPSFormat(value)) {
            classes[key] = { "is-valid": true };
          } else {
            classes[key] = { "is-invalid": true };
          }
        } else {
          classes[key] = {};
        }
      });
      return classes;
    },
    awgFields() {
      return {
        Jc: this.newConfiguration.Jc,
        Jmin: this.newConfiguration.Jmin,
        Jmax: this.newConfiguration.Jmax,
        S1: this.newConfiguration.S1,
        S2: this.newConfiguration.S2,
        H1: this.newConfiguration.H1,
        H2: this.newConfiguration.H2,
        H3: this.newConfiguration.H3,
        H4: this.newConfiguration.H4,
      };
    },
    cpsFields() {
      return {
        I1: this.newConfiguration.I1,
        I2: this.newConfiguration.I2,
        I3: this.newConfiguration.I3,
        I4: this.newConfiguration.I4,
        I5: this.newConfiguration.I5,
      };
    },
    awgFieldValidity() {
      const validity = {};
      ["Jc", "Jmin", "Jmax", "S1", "S2", "H1", "H2", "H3", "H4"].forEach((key) => {
        const classes = {};
        if (this.isAWGParamValid(key)) classes["is-valid"] = true;
        if (this.isAWGParamInvalid(key)) classes["is-invalid"] = true;
        validity[key] = classes;
      });
      return validity;
    },
  },
  watch: {
    "newConfiguration.PreUp"(newVal, oldVal) {
      if (oldVal && newVal !== oldVal) this.hasUnsavedChanges = true;
    },
    "newConfiguration.PostDown"(newVal, oldVal) {
      if (oldVal && newVal !== oldVal) this.hasUnsavedChanges = true;
    },
    "newConfiguration.PostUp"(newVal, oldVal) {
      if (oldVal && newVal !== oldVal) this.hasUnsavedChanges = true;
    },
    "newConfiguration.PreDown"(newVal, oldVal) {
      if (oldVal && newVal !== oldVal) this.hasUnsavedChanges = true;
    },
    "newConfiguration.ConfigurationName"(newVal) {
      let ele = document.querySelector("#ConfigurationName");
      if (!ele) return;
      ele.classList.remove("is-invalid", "is-valid");
      const isInvalid =
        !/^[a-zA-Z0-9_=+.-]{1,15}$/.test(newVal) ||
        newVal.length === 0 ||
        this.store.Configurations.find((x) => x.Name === newVal);
      if (isInvalid) {
        ele.classList.add("is-invalid");
      } else {
        ele.classList.add("is-valid");
        if (!this.isManualIPTables) {
          this.updateIPTablesScripts();
        }
      }
    },
    "newConfiguration.Address"(newVal) {
      const ele = document.querySelector("#Address");
      if (!ele) return;
      ele.classList.remove("is-invalid", "is-valid");
      try {
        if (!newVal || newVal.trim().split("/").filter((x) => x.length > 0).length !== 2) {
          throw new Error();
        }
        parse(newVal);
        this.numberOfAvailableIPs = "Calculating...";
        ele.classList.add("is-valid");
        if (!this.isManualIPTables) {
          this.updateIPTablesScripts();
        }
      } catch (e) {
        this.numberOfAvailableIPs = "0";
        ele.classList.add("is-invalid");
      }
    },
    "newConfiguration.Protocol"(newVal) {
      if (this.torEnabled && !this.isManualIPTables) {
        this.updateIPTablesScripts();
      }
    },
    iptablesEnabled(newVal) {
      if (!this.isManualIPTables) {
        this.updateIPTablesScripts();
      }
    },
    newConfiguration: {
      deep: true,
      handler(newVal, oldVal) {
        const relevantFields = ["ConfigurationName", "Address", "Protocol"];
        const hasRelevantChanges = relevantFields.some((field) => newVal[field] !== oldVal[field]);
        if (hasRelevantChanges && this.torEnabled && !this.isManualIPTables) {
          this.updateIPTablesScripts();
        }
      },
    },
    "newConfiguration.ListenPort"(newVal) {
      const ele = document.querySelector("#ListenPort");
      if (!ele) return;
      ele.classList.remove("is-invalid", "is-valid");
      if (newVal === "" || newVal < 0 || newVal > 65353 || !Number.isInteger(+newVal)) {
        ele.classList.add("is-invalid");
      } else {
        ele.classList.add("is-valid");
      }
    },
    "newConfiguration.PrivateKey": {
      handler(newVal) {
        if (newVal && window.wireguard) {
          try {
            this.newConfiguration.PublicKey = window.wireguard.generatePublicKey(newVal);
          } catch (e) {
            // ignore
          }
        }
      },
    },
    "newConfiguration.Jc"(newVal) {
      const ele = document.querySelector("#Jc");
      if (!ele) return;
      ele.classList.remove("is-invalid", "is-valid");
      if (newVal === "" || newVal < 1 || newVal > 128 || !Number.isInteger(+newVal)) {
        ele.classList.add("is-invalid");
      } else {
        ele.classList.add("is-valid");
      }
    },
    "newConfiguration.Jmin"(newVal) {
      const ele = document.querySelector("#Jmin");
      if (!ele) return;
      ele.classList.remove("is-invalid", "is-valid");
      const Jmax = this.newConfiguration.Jmax;
      if (newVal === "" || newVal < 0 || newVal > 1280 || (Jmax !== "" && +newVal >= +Jmax)) {
        ele.classList.add("is-invalid");
      } else {
        ele.classList.add("is-valid");
      }
    },
    "newConfiguration.Jmax"(newVal) {
      const ele = document.querySelector("#Jmax");
      if (!ele) return;
      ele.classList.remove("is-invalid", "is-valid");
      const Jmin = this.newConfiguration.Jmin;
      if (newVal === "" || newVal <= 0 || newVal > 1280 || (Jmin !== "" && +newVal <= +Jmin)) {
        ele.classList.add("is-invalid");
      } else {
        ele.classList.add("is-valid");
      }
    },
    "newConfiguration.S1"(newVal) {
      const ele = document.querySelector("#S1");
      if (!ele) return;
      ele.classList.remove("is-invalid", "is-valid");
      const S2 = this.newConfiguration.S2;
      if (newVal === "" || newVal < 15 || newVal > 150 || (S2 !== "" && +newVal + 56 === +S2)) {
        ele.classList.add("is-invalid");
      } else {
        ele.classList.add("is-valid");
      }
    },
    "newConfiguration.S2"(newVal) {
      const ele = document.querySelector("#S2");
      if (!ele) return;
      ele.classList.remove("is-invalid", "is-valid");
      const S1 = this.newConfiguration.S1;
      if (newVal === "" || newVal < 15 || newVal > 150 || (S1 !== "" && +S1 + 56 === +newVal)) {
        ele.classList.add("is-invalid");
      } else {
        ele.classList.add("is-valid");
      }
    },
    "newConfiguration.H1"(newVal) {
      this.validateHValues();
    },
    "newConfiguration.H2"(newVal) {
      this.validateHValues();
    },
    "newConfiguration.H3"(newVal) {
      this.validateHValues();
    },
    "newConfiguration.H4"(newVal) {
      this.validateHValues();
    },
  },
  mounted() {
    const fileUpload = document.querySelector("#fileUpload");
    if (fileUpload) {
      fileUpload.addEventListener("change", this.readFile, false);
    }
  },
};
</script>

<template>
  <div class="mt-md-5 mt-3 text-body">
    <div class="ms-sm-auto d-flex mb-4 gap-2 flex-column">
      <!-- Form -->
      <form class="text-body d-flex flex-column gap-3" @submit.prevent="saveNewConfiguration">
        <ConfigurationForm
          :configuration-name="newConfiguration.ConfigurationName"
          :listen-port="newConfiguration.ListenPort"
          :address="newConfiguration.Address"
          :private-key="newConfiguration.PrivateKey"
          :public-key="newConfiguration.PublicKey"
          :protocol="newConfiguration.Protocol"
          :tor-enabled="torEnabled"
          :is-manual-i-p-tables="isManualIPTables"
          :loading="loading"
          :error="error"
          :error-message="errorMessage"
          :number-of-available-i-ps="numberOfAvailableIPs"
          :is-config-name-valid="isConfigNameValid"
          :is-config-name-invalid="isConfigNameInvalid"
          :is-listen-port-valid="isListenPortValid"
          :is-listen-port-invalid="isListenPortInvalid"
          :is-address-valid="isAddressValid"
          :is-address-invalid="isAddressInvalid"
          @update:configuration-name="newConfiguration.ConfigurationName = $event"
          @update:listen-port="newConfiguration.ListenPort = $event"
          @update:address="newConfiguration.Address = $event"
          @update:private-key="newConfiguration.PrivateKey = $event"
          @update:protocol="newConfiguration.Protocol = $event"
          @toggle-iptables="toggleIPTables"
          @generate-keypair="wireguardGenerateKeypair"
          @upload-file="openFileUpload"
          @validate-listen-port="validateListenPort"
        />

        <AdvancedSettings
          :is-a-w-g-open="isAWGOpen"
          :protocol="newConfiguration.Protocol"
          :awg-fields="awgFields"
          :cps-fields="cpsFields"
          :auto-generate-c-p-s="newConfiguration.autoGenerateCPS"
          :descriptions="descriptions"
          :awg-field-validity="awgFieldValidity"
          :cps-validation-classes="cpsValidationClasses"
          @toggle-a-w-g-open="isAWGOpen = !isAWGOpen"
          @update:awg-field="onUpdateAWGField"
          @update:cps-field="onUpdateCPSField"
          @toggle-c-p-s="newConfiguration.autoGenerateCPS = !newConfiguration.autoGenerateCPS; handleCPSToggle()"
        />

        <hr />

        <IpTablesScripts
          :selected-field="selectedField"
          :has-unsaved-changes="hasUnsavedChanges"
          :is-manual-i-p-tables="isManualIPTables"
          :loading="loading"
          :script-values="{
            PreUp: newConfiguration.PreUp,
            PreDown: newConfiguration.PreDown,
            PostUp: newConfiguration.PostUp,
            PostDown: newConfiguration.PostDown,
          }"
          @select-field="selectedField = $event"
          @update:script-value="onUpdateScriptValue"
          @toggle-manual="isManualIPTables = !isManualIPTables; handleManualIPTablesToggle()"
          @deselect-field="selectedField = null"
        />

        <!-- Submit Button -->
        <button
          class="btn btn-dark btn-brand rounded-3 px-3 py-2 shadow ms-auto"
          :disabled="!goodToSubmit || loading || success"
        >
          <span v-if="success" class="d-flex w-100">
            <LocaleText t="Success"></LocaleText>!
            <i class="bi bi-check-circle-fill ms-2"></i>
          </span>
          <span v-else-if="!loading" class="d-flex w-100">
            <i class="bi bi-save-fill me-2"></i>
            <LocaleText t="Save"></LocaleText>
          </span>
          <span v-else class="d-flex w-100 align-items-center">
            <LocaleText t="Saving..."></LocaleText>
            <span class="ms-2 spinner-border spinner-border-sm" role="status"> </span>
          </span>
        </button>
      </form>
    </div>
  </div>
</template>

<style scoped>
</style>
