<script>
export default {
  name: "NavBrand",
  props: {
    activeCrossServer: { type: Object, default: null },
  },
  data() {
    return {
      matrixInterval: null,
      handleResize: null,
    };
  },
  computed: {
    activeCrossServerHost() {
      if (this.activeCrossServer) {
        return this.activeCrossServer.host;
      }
      return undefined;
    },
  },
  mounted() {
    this.$nextTick(() => {
      this.initMatrixRain();
    });
  },
  beforeUnmount() {
    if (this.matrixInterval) {
      clearInterval(this.matrixInterval);
    }
    if (this.handleResize) {
      window.removeEventListener("resize", this.handleResize);
    }
  },
  methods: {
    initMatrixRain() {
      const navBrand = this.$el.querySelector(".nav-brand.matrix-rain-bg");
      const navBrandMobile = this.$el.querySelector(".nav-brand-mobile.matrix-rain-bg");

      if (navBrand) {
        this.createMatrixCanvas(navBrand);
      }
      if (navBrandMobile) {
        this.createMatrixCanvas(navBrandMobile);
      }
    },
    createMatrixCanvas(container) {
      const canvas = document.createElement("canvas");
      canvas.className = "matrix-canvas";
      canvas.style.position = "absolute";
      canvas.style.top = "0";
      canvas.style.left = "0";
      canvas.style.width = "100%";
      canvas.style.height = "100%";
      canvas.style.pointerEvents = "none";
      canvas.style.zIndex = "1";
      canvas.style.opacity = "0.3";

      container.insertBefore(canvas, container.firstChild);
      container.style.position = "relative";
      container.style.overflow = "hidden";

      const content = container.querySelector(".position-relative, .d-flex");
      if (content) {
        content.style.position = "relative";
        content.style.zIndex = "2";
      }

      this.startMatrixAnimation(canvas);
    },
    startMatrixAnimation(canvas) {
      const ctx = canvas.getContext("2d");
      ctx.imageSmoothingEnabled = false;
      ctx.textRendering = "geometricPrecision";

      const config = {
        delay: 0,
        fadeFactor: 0.15,
        interval: 120,
        colors: {
          primary: "#808080",
          secondary: "#a0a0a0",
          purple: { head: "#606060", tail: "#404040" },
          orange: { head: "#707070", tail: "#505050" },
          cyan: "#909090",
        },
      };

      const fontSize = 12;
      const tileSize = fontSize + 2;
      const fontFamily = "Consolas, monospace";
      let columns = [];

      const getRandomStackHeight = () => {
        const maxStackHeight = Math.ceil(canvas.height / tileSize);
        return Math.floor(Math.random() * (maxStackHeight - 5 + 1)) + 5;
      };

      const getRandomText = () => {
        const easterEggs = ["weir", "noxis", "james", "wireguard", "amnezia", "WireGate"];
        const showEasterEgg = Math.random() < 0.002;
        if (showEasterEgg) {
          return {
            word: easterEggs[Math.floor(Math.random() * easterEggs.length)],
            isEasterEgg: true,
            charIndex: 0,
          };
        }
        return {
          char: String.fromCharCode(Math.floor(Math.random() * (126 - 33 + 1)) + 33),
          isEasterEgg: false,
        };
      };

      const getRandomColor = () => {
        const rand = Math.random();
        if (rand < 0.7) {
          return { color: config.colors.primary, glow: "#00ff2d", type: "green" };
        } else if (rand < 0.85) {
          return { color: config.colors.secondary, glow: "#33ff33", type: "green" };
        } else if (rand < 0.95) {
          return { color: config.colors.purple, glow: "#b31fff", type: "purple" };
        } else {
          return { color: config.colors.orange, glow: "#ff7b00", type: "orange" };
        }
      };

      const initColumns = () => {
        columns = [];
        const columnCount = Math.floor(canvas.width / tileSize);
        for (let i = 0; i < columnCount; i++) {
          const colorInfo = getRandomColor();
          columns.push({
            x: i * tileSize,
            stackCounter: Math.floor(Math.random() * 30),
            stackHeight: getRandomStackHeight(),
            colorInfo: colorInfo,
            intensity: 0.6 + Math.random() * 0.3,
            headPos: 0,
            easterEgg: null,
          });
        }
      };

      const resizeCanvas = () => {
        const dpr = window.devicePixelRatio || 1;
        const rect = canvas.getBoundingClientRect();
        if (rect.width === 0 || rect.height === 0) return;
        canvas.width = rect.width * dpr;
        canvas.height = rect.height * dpr;
        canvas.style.width = `${rect.width}px`;
        canvas.style.height = `${rect.height}px`;
        ctx.scale(dpr, dpr);
      };

      const draw = () => {
        if (canvas.width === 0 || canvas.height === 0) return;
        ctx.font = `bold ${fontSize}px ${fontFamily}`;
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillStyle = `rgba(0, 0, 0, ${config.fadeFactor})`;
        ctx.fillRect(0, 0, canvas.width, canvas.height);

        columns.forEach((column) => {
          ctx.shadowBlur = 0;
          const stackProgress = column.stackCounter / column.stackHeight;
          let opacity = column.intensity * (1 - stackProgress * 0.2);

          let text;
          if (column.easterEgg) {
            text = {
              char: column.easterEgg.word[column.easterEgg.charIndex],
              isEasterEgg: true,
            };
            column.easterEgg.charIndex++;
            if (column.easterEgg.charIndex >= column.easterEgg.word.length) {
              column.easterEgg = null;
            }
          } else {
            text = getRandomText();
            if (text.isEasterEgg) {
              column.easterEgg = { word: text.word, charIndex: 1 };
              text.char = text.word[0];
            }
          }

          if (text.isEasterEgg) {
            ctx.shadowBlur = 1;
            ctx.shadowColor = config.colors.cyan;
            ctx.fillStyle = `${config.colors.cyan}${Math.floor(opacity * 255)
              .toString(16)
              .padStart(2, "0")}`;
          } else if (column.colorInfo.type === "purple" || column.colorInfo.type === "orange") {
            column.intensity = 0.7 + Math.sin(Date.now() * 0.003) * 0.2;
            const colorType = column.colorInfo.type;
            const headColor = config.colors[colorType].head;
            const r = parseInt(headColor.slice(1, 3), 16);
            const g = parseInt(headColor.slice(3, 5), 16);
            const b = parseInt(headColor.slice(5, 7), 16);
            ctx.fillStyle = `rgba(${r}, ${g}, ${b}, ${opacity * 0.8})`;
          } else {
            opacity *= 0.7;
            ctx.fillStyle = column.colorInfo.color.startsWith("#")
              ? `${column.colorInfo.color}${Math.floor(opacity * 255)
                  .toString(16)
                  .padStart(2, "0")}`
              : column.colorInfo.color;
          }

          ctx.fillText(
            text.char,
            Math.round(column.x + tileSize / 2),
            Math.round(column.stackCounter * tileSize + tileSize / 2)
          );

          column.stackCounter++;
          if (column.stackCounter >= column.stackHeight) {
            column.stackCounter = 0;
            column.stackHeight = getRandomStackHeight();
            const newColorInfo = getRandomColor();
            column.colorInfo = newColorInfo;
            column.intensity =
              column.colorInfo.type === "green"
                ? 0.6 + Math.random() * 0.3
                : 0.7 + Math.random() * 0.2;
          }
        });
      };

      resizeCanvas();
      initColumns();
      this.matrixInterval = setInterval(draw, config.interval);

      let resizeTimeout;
      const handleResize = () => {
        clearTimeout(resizeTimeout);
        resizeTimeout = setTimeout(() => {
          clearInterval(this.matrixInterval);
          resizeCanvas();
          initColumns();
          this.matrixInterval = setInterval(draw, config.interval);
        }, 100);
      };
      window.addEventListener("resize", handleResize);
      this.handleResize = handleResize;
    },
  },
};
</script>

<template>
  <div>
    <!-- Desktop Logo and Title -->
    <div
      class="text-white m-0 py-3 mb-3 nav-brand d-flex flex-wrap align-items-center justify-content-between d-none d-md-flex matrix-rain-bg"
    >
      <div class="position-relative d-flex align-items-center">
        <div class="responsive-title-container d-flex">
          <div class="logo-column me-2">
            <img src="/img/logo.png" alt="WireGate Logo" class="logo-image" />
          </div>
          <div class="title-column">
            <div class="responsive-title">WireGate</div>
            <div class="responsive-subtitle">Dashboard</div>
          </div>
        </div>
      </div>
      <small
        class="d-inline-flex align-items-center"
        v-if="activeCrossServerHost !== undefined"
      >
        <i class="bi bi-hdd-rack-fill me-2"></i>
        <span class="text-truncate">{{ activeCrossServerHost }}</span>
      </small>
    </div>

    <!-- Mobile Logo and Title -->
    <div
      class="text-white m-0 py-2 mb-2 nav-brand-mobile d-flex align-items-center d-none matrix-rain-bg"
    >
      <img src="/img/logo.png" alt="WireGate Logo" class="mobile-logo me-2" />
      <div class="d-flex flex-column">
        <span class="mobile-title">WireGate</span>
        <span class="mobile-subtitle">Dashboard</span>
      </div>
    </div>
  </div>
</template>

<style scoped>
/* Responsive title and subtitle styles */
.responsive-title-container {
  display: flex;
  align-items: center;
}

.logo-column {
  display: flex;
  align-items: center;
}

.logo-image {
  width: 50px;
  height: 50px;
}

.mobile-logo {
  width: 40px;
  height: 40px;
}

.title-column {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
}

.responsive-title {
  font-size: clamp(0.8rem, 3vw, 1.2rem);
  font-weight: 600;
  line-height: 1.2;
  word-wrap: break-word;
  overflow-wrap: break-word;
  hyphens: auto;
  margin: 0;
}

.responsive-subtitle {
  font-size: clamp(0.6rem, 2.5vw, 0.8rem);
  line-height: 1.3;
  word-wrap: break-word;
  overflow-wrap: break-word;
  white-space: nowrap;
  overflow: visible;
  text-overflow: unset;
  margin: 0;
  opacity: 0.75;
}

.nav-brand {
  min-height: auto;
  padding: 0.75rem 0.5rem !important;
  display: flex;
  align-items: flex-start;
}

.nav-brand .position-relative {
  display: flex;
  flex-direction: column;
  justify-content: flex-start;
  max-width: 100%;
  overflow: visible;
}

/* Mobile logo and title styles */
.nav-brand-mobile {
  padding: 0.5rem 1rem !important;
  border-bottom: 1px solid rgba(255, 255, 255, 0.1);
}

.mobile-title {
  font-size: 1rem;
  font-weight: 600;
  line-height: 1.2;
  color: white;
}

.mobile-subtitle {
  font-size: 0.7rem;
  line-height: 1;
  color: rgba(255, 255, 255, 0.75);
}

/* Matrix Rain Background Effect */
.matrix-rain-bg {
  position: relative;
  overflow: hidden;
  background: linear-gradient(234deg, #404040 0%, #202020 100%) !important;
  animation: matrixGradient 8s ease-in-out infinite;
}

@keyframes matrixGradient {
  0% {
    background: linear-gradient(234deg, #404040 0%, #202020 100%) !important;
  }
  100% {
    background: linear-gradient(594deg, #404040 0%, #202020 100%) !important;
  }
}

.matrix-canvas {
  position: absolute;
  top: 0;
  left: 0;
  width: 100%;
  height: 100%;
  pointer-events: none;
  z-index: 1;
  opacity: 0.3;
}

.matrix-rain-bg > * {
  position: relative;
  z-index: 2;
}

.nav-brand-mobile.matrix-rain-bg {
  background: linear-gradient(234deg, #404040 0%, #202020 100%) !important;
  animation: matrixGradient 8s ease-in-out infinite;
}

/* Browser-styles: Responsive sizes */
@media screen and (max-width: 480px) {
  .responsive-title {
    font-size: 0.8rem;
  }
  .responsive-subtitle {
    font-size: 0.6rem;
  }
  .nav-brand {
    padding: 0.5rem 0.25rem !important;
  }
}

@media screen and (min-width: 481px) and (max-width: 576px) {
  .responsive-title {
    font-size: 0.9rem;
  }
  .responsive-subtitle {
    font-size: 0.65rem;
  }
}

@media screen and (min-width: 577px) and (max-width: 768px) {
  .responsive-title {
    font-size: 1.1rem;
  }
  .responsive-subtitle {
    font-size: 0.7rem;
  }
}

@media screen and (min-width: 769px) and (max-width: 1199px) {
  .responsive-title {
    font-size: 1.2rem;
  }
  .responsive-subtitle {
    font-size: 0.75rem;
  }
}

@media screen and (min-width: 1200px) {
  .responsive-title {
    font-size: 1.4rem;
  }
  .responsive-subtitle {
    font-size: 0.8rem;
  }
}

@media screen and (min-width: 1920px) {
  .responsive-title {
    font-size: 1.6rem;
  }
  .responsive-subtitle {
    font-size: 0.9rem;
  }
}

@media screen and (max-width: 320px) {
  .responsive-title {
    font-size: 0.9rem;
  }
  .responsive-subtitle {
    font-size: 0.55rem;
  }
  .nav-brand {
    padding: 0.25rem 0.1rem !important;
  }
}

@media screen and (max-height: 500px) and (orientation: landscape) {
  .nav-brand {
    padding: 0.25rem 0.5rem !important;
  }
  .nav-brand-mobile {
    padding: 0.25rem 0.5rem !important;
  }
}
</style>
