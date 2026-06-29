import { fileURLToPath, URL } from 'node:url'

import { defineConfig } from 'vite'
import {proxy} from "./proxy.js";
import vue from '@vitejs/plugin-vue'
import {v1} from "uuid";
import { vitePluginSri } from './vite-plugin-sri.js';

export default defineConfig(({mode}) => {
	// Strip console/debugger from any production build. We honor BOTH the
	// explicit DASHBOARD_MODE env (set by the Dockerfiles) and Vite's own
	// build mode (`vite build` defaults to mode === 'production'), so a plain
	// `vite build` / build.sh can never accidentally ship debug logs while the
	// dev server (mode === 'development') keeps them.
	//
	// Set DEBUG_LOGS=true to keep ALL console output even in production builds.
	// console.warn and console.error are ALWAYS preserved regardless of mode.
	const isProduction = process.env.DASHBOARD_MODE === 'production' || mode === 'production';
	const keepAllLogs = process.env.DEBUG_LOGS === 'true';

	// Only drop debug-level logs in production (warn/error are always preserved).
	// When keepAllLogs is set, nothing is stripped.
	const dropConsole = isProduction && !keepAllLogs;
	const pureFuncsToDrop = dropConsole
		? ['console.log', 'console.info', 'console.debug']
		: [];
	
	if (mode === 'electron'){
		return {
			emptyOutDir: false,
			base: './',
			plugins: [
				vue(),
			],
			resolve: {
				alias: {
					'@': fileURLToPath(new URL('./src', import.meta.url))
				}
			},
			build: {
				target: "es2022",
				outDir: '../../../../WireGate-Desktop',
				minify: 'terser',
				terserOptions: {
					compress: {
						drop_console: dropConsole,
						drop_debugger: dropConsole,
						pure_funcs: pureFuncsToDrop
					}
				},
				rollupOptions: {
					output: {
						entryFileNames: `assets/[name]-[hash].js`,
						chunkFileNames: `assets/[name]-[hash].js`,
						assetFileNames: `assets/[name]-[hash].[ext]`
					}
				}
			}
		}
	}

	return {
		base: "/static/app/dist",
		plugins: [
			vue(),
			vitePluginSri(), // Add Subresource Integrity (SRI) attributes
		],
		resolve: {
			alias: {
				'@': fileURLToPath(new URL('./src', import.meta.url))
			}
		},
		server:{
			proxy: {
				'^(/static/app/dist)?/api(/|$|\\?)': {
					target: proxy.replace(/\/$/, ''), // Remove trailing slash
					changeOrigin: true,
					ws: true, // Enable WebSocket proxying
					secure: false,
					rewrite: (path) => path.replace(/^\/static\/app\/dist/, ''),
					configure: (proxy, _options) => {
						proxy.on('error', (err, _req, _res) => {
							console.log('Vite proxy error:', err);
						});
						proxy.on('proxyReqWs', (proxyReq, _req, _socket) => {
							console.log('Vite WebSocket proxy request:', proxyReq.path);
						});
					}
				}
			},
			host: '0.0.0.0'
		},
		build: {
			target: "es2022",
			outDir: 'dist',
			minify: 'terser',
			terserOptions: {
				compress: {
					drop_console: dropConsole,
					drop_debugger: dropConsole,
					pure_funcs: pureFuncsToDrop
				}
			},
			rollupOptions: {
				output: {
					entryFileNames: `assets/[name]-[hash].js`,
					chunkFileNames: `assets/[name]-[hash].js`,
					assetFileNames: `assets/[name]-[hash].[ext]`
				}
			}
		}
	}
})