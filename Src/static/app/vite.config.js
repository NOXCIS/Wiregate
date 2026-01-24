import { fileURLToPath, URL } from 'node:url'

import { defineConfig } from 'vite'
import {proxy} from "./proxy.js";
import vue from '@vitejs/plugin-vue'
import {v1} from "uuid";
import { vitePluginSri } from './vite-plugin-sri.js';

export default defineConfig(({mode}) => {
	// Check if DASHBOARD_MODE is set to 'prod'
	const isProduction = process.env.DASHBOARD_MODE === 'production';
	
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
						drop_console: isProduction,
						drop_debugger: isProduction,
						pure_funcs: ['console.log', 'console.info', 'console.debug', 'console.warn']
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
				'/api': {
					target: proxy.replace(/\/$/, ''), // Remove trailing slash
					changeOrigin: true,
					ws: true, // Enable WebSocket proxying
					secure: false,
					rewrite: (path) => path, // Don't rewrite the path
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
					drop_console: isProduction,
					drop_debugger: isProduction,
					pure_funcs: ['console.log', 'console.info', 'console.debug', 'console.warn']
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