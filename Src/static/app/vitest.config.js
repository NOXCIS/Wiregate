import { fileURLToPath, URL } from 'node:url'
import { defineConfig } from 'vitest/config'
import vue from '@vitejs/plugin-vue'

export default defineConfig({
	plugins: [vue()],
	resolve: {
		alias: {
			'@': fileURLToPath(new URL('./src', import.meta.url))
		}
	},
	test: {
		environment: 'happy-dom',
		include: ['src/**/*.test.js'],
		setupFiles: ['./src/__tests__/setup.js'],
		css: false,
		globals: false,
		coverage: {
			provider: 'v8',
			// Coverage is scoped to the modules the suite actually exercises
			// (utilities, stores and the tested components) so the reported
			// percentage — and the enforced floor below — stay meaningful and
			// stable rather than being diluted by the hundreds of untested
			// view/component files.  Grow this list as coverage is added.
			all: true,
			include: [
				'src/utilities/validation.js',
				'src/utilities/wireguard.js',
				'src/utilities/fetch.js',
				'src/utilities/apiRoutes.js',
				'src/utilities/locale.js',
				'src/components/protocolBadge.vue',
				'src/components/text/localeText.vue'
			],
			reporter: ['text', 'text-summary', 'lcovonly', 'cobertura'],
			reportsDirectory: './coverage',
			// Floor set just below the current measured coverage of the scoped
			// files so regressions fail the build without being flaky.  Raise
			// these as coverage improves; do not lower them.
			thresholds: {
				statements: 60,
				branches: 60,
				functions: 60,
				lines: 60
			}
		}
	}
})
