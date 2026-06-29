/**
 * Tests for utilities/wireguard.js
 *
 * Covers: WireGuard key generation (Curve25519), public key derivation,
 * base64 encoding/decoding, and key format validation from
 * WireguardConfigurationsStore.
 */
import { describe, expect, it, beforeEach, vi } from 'vitest'
import { setActivePinia, createPinia } from 'pinia'

// Mock locale utility before importing the store (its state() calls GetLocale)
vi.mock('@/utilities/locale.js', () => ({
	GetLocale: (key) => key
}))

import { WireguardConfigurationsStore } from '@/stores/WireguardConfigurationsStore.js'

// The wireguard.js module attaches to window.wireguard, so we need to
// import it to execute the IIFE and populate the global.
import '@/utilities/wireguard.js'

describe('window.wireguard key generation', () => {
	it('generateKeypair produces valid keys', () => {
		const keypair = window.wireguard.generateKeypair()

		// Private key: 44-char base64, Curve25519 (32 bytes)
		expect(keypair.privateKey).toHaveLength(44)
		expect(keypair.privateKey).toMatch(/^[A-Za-z0-9+/]{43}=$/)

		// Public key: 44-char base64
		expect(keypair.publicKey).toHaveLength(44)
		expect(keypair.publicKey).toMatch(/^[A-Za-z0-9+/]{43}=$/)

		// Preshared key: 44-char base64
		expect(keypair.presharedKey).toHaveLength(44)
		expect(keypair.presharedKey).toMatch(/^[A-Za-z0-9+/]{43}=$/)
	})

	it('generateKeypair produces different keys each time', () => {
		const kp1 = window.wireguard.generateKeypair()
		const kp2 = window.wireguard.generateKeypair()

		expect(kp1.privateKey).not.toBe(kp2.privateKey)
		expect(kp1.publicKey).not.toBe(kp2.publicKey)
		expect(kp1.presharedKey).not.toBe(kp2.presharedKey)
	})

	it('generatePublicKey derives correct public key from private key', () => {
		const keypair = window.wireguard.generateKeypair()
		const derived = window.wireguard.generatePublicKey(keypair.privateKey)

		expect(derived).toBe(keypair.publicKey)
	})

	it('generatePublicKey returns 44-char base64 string', () => {
		const kp = window.wireguard.generateKeypair()
		const pub = window.wireguard.generatePublicKey(kp.privateKey)

		expect(pub).toHaveLength(44)
		expect(pub).toMatch(/^[A-Za-z0-9+/]{43}=$/)
	})
})

describe('wireguard key format validation (store helpers)', () => {
	let store

	beforeEach(() => {
		setActivePinia(createPinia())
		store = WireguardConfigurationsStore()
	})

	describe('checkWGKeyLength', () => {
		it('accepts valid base64-encoded 32-byte keys (44 chars)', () => {
			const kp = window.wireguard.generateKeypair()
			expect(store.checkWGKeyLength(kp.privateKey)).toBe(true)
			expect(store.checkWGKeyLength(kp.publicKey)).toBe(true)
		})

		it('rejects keys that are too short', () => {
			expect(store.checkWGKeyLength('abc')).toBe(false)
			expect(store.checkWGKeyLength('')).toBe(false)
		})

		it('rejects keys with invalid base64 characters', () => {
			expect(store.checkWGKeyLength('!!!')).toBe(false)
			expect(store.checkWGKeyLength('not a valid key!!!')).toBe(false)
		})

		it('rejects keys that are too long', () => {
			expect(store.checkWGKeyLength('A'.repeat(45))).toBe(false)
		})
	})

	describe('regexCheckIP', () => {
		it('accepts valid IPv4 addresses', () => {
			expect(store.regexCheckIP('192.168.1.1')).toBe(true)
			expect(store.regexCheckIP('10.0.0.1')).toBe(true)
			expect(store.regexCheckIP('0.0.0.0')).toBe(true)
			expect(store.regexCheckIP('255.255.255.255')).toBe(true)
			expect(store.regexCheckIP('172.16.254.1')).toBe(true)
		})

		it('accepts valid IPv6 addresses', () => {
			expect(store.regexCheckIP('::1')).toBe(true)
			expect(store.regexCheckIP('2001:db8::1')).toBe(true)
			expect(store.regexCheckIP('fe80::1')).toBe(true)
			expect(store.regexCheckIP('::ffff:192.0.2.1')).toBe(true)
		})

		it('rejects invalid IP addresses', () => {
			expect(store.regexCheckIP('256.256.256.256')).toBe(false)
			expect(store.regexCheckIP('192.168.1')).toBe(false)
			expect(store.regexCheckIP('not-an-ip')).toBe(false)
			expect(store.regexCheckIP('')).toBe(false)
		})
	})

	describe('checkCIDR', () => {
		it('accepts valid CIDR notations', () => {
			expect(store.checkCIDR('10.0.0.0/24')).toBe(true)
			expect(store.checkCIDR('192.168.1.0/24')).toBe(true)
			expect(store.checkCIDR('::1/128')).toBe(true)
		})

		it('rejects invalid CIDR', () => {
			expect(store.checkCIDR('not-cidr')).toBe(false)
			expect(store.checkCIDR('')).toBe(false)
		})
	})
})
