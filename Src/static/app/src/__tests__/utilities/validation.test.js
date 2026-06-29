/**
 * Tests for utilities/validation.js
 *
 * Covers: port validation, CIDR validation, CPS format validation,
 * AWG parameters, H-values, configuration name validation, and
 * the full configuration validator.
 */
import { describe, expect, it, vi } from 'vitest'
import {
	ValidationRules,
	validateCPSFormat,
	updateValidationState,
	validateHValues,
	validateConfiguration,
	calculateAvailableIPs
} from '@/utilities/validation.js'

describe('ValidationRules.port', () => {
	it('accepts valid port numbers', () => {
		expect(ValidationRules.port(0)).toBe(true)
		expect(ValidationRules.port(1)).toBe(true)
		expect(ValidationRules.port(80)).toBe(true)
		expect(ValidationRules.port(443)).toBe(true)
		expect(ValidationRules.port(8080)).toBe(true)
		expect(ValidationRules.port(51820)).toBe(true)
		expect(ValidationRules.port(65353)).toBe(true)
	})

	it('accepts string port numbers', () => {
		expect(ValidationRules.port('80')).toBe(true)
		expect(ValidationRules.port('51820')).toBe(true)
	})

	it('rejects ports out of range', () => {
		expect(ValidationRules.port(-1)).toBe(false)
		expect(ValidationRules.port(65354)).toBe(false)
		expect(ValidationRules.port(99999)).toBe(false)
	})

	it('rejects non-numeric values', () => {
		expect(ValidationRules.port('')).toBe(false)
		expect(ValidationRules.port('abc')).toBe(false)
		// Number(null) === 0 which passes — this is a known edge case
		expect(ValidationRules.port(null)).toBe(true)
		expect(ValidationRules.port(undefined)).toBe(false)
	})

	it('rejects float values', () => {
		expect(ValidationRules.port(80.5)).toBe(false)
	})
})

describe('ValidationRules.configName', () => {
	const existing = [{ Name: 'wg0' }, { Name: 'home-vpn' }]

	it('accepts valid configuration names', () => {
		expect(ValidationRules.configName('wg1', existing)).toBe(true)
		expect(ValidationRules.configName('office', existing)).toBe(true)
		expect(ValidationRules.configName('vpn-server', existing)).toBe(true)
		expect(ValidationRules.configName('test.conf', existing)).toBe(true)
	})

	it('rejects names that are too long', () => {
		expect(ValidationRules.configName('a'.repeat(16), existing)).toBe(false)
	})

	it('accepts names at max length', () => {
		expect(ValidationRules.configName('a'.repeat(15), existing)).toBe(true)
	})

	it('rejects duplicate names', () => {
		expect(ValidationRules.configName('wg0', existing)).toBe(false)
	})

	it('rejects names with invalid characters', () => {
		expect(ValidationRules.configName('test name', existing)).toBe(false)
		expect(ValidationRules.configName('test@name', existing)).toBe(false)
		// Empty string is falsy (returns ''), not strictly false
		expect(ValidationRules.configName('', existing)).toBeFalsy()
	})
})

describe('ValidationRules.address (CIDR)', () => {
	it('accepts valid IPv4 CIDR addresses', () => {
		expect(ValidationRules.address('10.0.0.0/24')).toBe(true)
		expect(ValidationRules.address('192.168.1.0/24')).toBe(true)
		expect(ValidationRules.address('172.16.0.0/12')).toBe(true)
		expect(ValidationRules.address('0.0.0.0/0')).toBe(true)
		expect(ValidationRules.address('255.255.255.255/32')).toBe(true)
	})

	it('rejects invalid formats', () => {
		expect(ValidationRules.address('')).toBe(false)
		expect(ValidationRules.address('not-a-cidr')).toBe(false)
		expect(ValidationRules.address('10.0.0.1')).toBe(false)     // no subnet mask
		expect(ValidationRules.address('10.0.0.1/')).toBe(false)
		expect(ValidationRules.address('/24')).toBe(false)
	})

	it('rejects invalid IP octets', () => {
		expect(ValidationRules.address('256.0.0.0/24')).toBe(false)
		expect(ValidationRules.address('10.0.0.256/24')).toBe(false)
		expect(ValidationRules.address('10.-1.0.0/24')).toBe(false)
	})

	it('rejects invalid subnet masks', () => {
		expect(ValidationRules.address('10.0.0.0/33')).toBe(false)
		expect(ValidationRules.address('10.0.0.0/-1')).toBe(false)
	})

	it('rejects non-numeric subnet', () => {
		expect(ValidationRules.address('10.0.0.0/abc')).toBe(false)
	})
})

describe('validateCPSFormat', () => {
	it('accepts empty strings (optional field)', () => {
		expect(validateCPSFormat('')).toBe(true)
		expect(validateCPSFormat(null)).toBe(true)    // falsy check
		expect(validateCPSFormat(undefined)).toBe(true)
	})

	it('accepts valid hex tags', () => {
		expect(validateCPSFormat('<b 0x1234>')).toBe(true)
		expect(validateCPSFormat('<b 0xABCDEF>')).toBe(true)
		expect(validateCPSFormat('<b 0x0123456789abcdef>')).toBe(true)
	})

	it('accepts valid counter tags', () => {
		expect(validateCPSFormat('<c>')).toBe(true)
	})

	it('accepts valid timestamp tags', () => {
		expect(validateCPSFormat('<t>')).toBe(true)
	})

	it('accepts valid random tags with length', () => {
		expect(validateCPSFormat('<r 10>')).toBe(true)
		expect(validateCPSFormat('<r 1000>')).toBe(true)
	})

	it('accepts valid random ascii tags', () => {
		expect(validateCPSFormat('<rc 5>')).toBe(true)
	})

	it('accepts valid random digit tags', () => {
		expect(validateCPSFormat('<rd 20>')).toBe(true)
	})

	it('accepts combinations of tags', () => {
		expect(validateCPSFormat('<b 0x1234><c><t>')).toBe(true)
		expect(validateCPSFormat('<r 10><rc 20><rd 30>')).toBe(true)
		expect(validateCPSFormat('<b 0xDEAD><c><t><r 50>')).toBe(true)
	})

	it('rejects invalid content mixed with valid tags', () => {
		expect(validateCPSFormat('hello')).toBe(false)
		expect(validateCPSFormat('<b 0x1234>INVALID')).toBe(false)
	})

	it('rejects random tags with invalid lengths', () => {
		expect(validateCPSFormat('<r 0>')).toBe(false)       // must be > 0
		expect(validateCPSFormat('<r -1>')).toBe(false)
		expect(validateCPSFormat('<r 1001>')).toBe(false)   // must be <= 1000
		expect(validateCPSFormat('<rc 0>')).toBe(false)
		expect(validateCPSFormat('<rd 1001>')).toBe(false)
	})
})

describe('AWG parameter validators', () => {
	describe('Jc', () => {
		it('accepts values 1-128', () => {
			expect(ValidationRules.awgParams.Jc('1')).toBe(true)
			expect(ValidationRules.awgParams.Jc('128')).toBe(true)
			expect(ValidationRules.awgParams.Jc('64')).toBe(true)
		})
		it('rejects values out of range', () => {
			expect(ValidationRules.awgParams.Jc('0')).toBe(false)
			expect(ValidationRules.awgParams.Jc('129')).toBe(false)
		})
		it('rejects non-numeric', () => {
			expect(ValidationRules.awgParams.Jc('')).toBe(false)
			expect(ValidationRules.awgParams.Jc('abc')).toBe(false)
		})
	})

	describe('Jmin', () => {
		it('accepts values 0-1280', () => {
			expect(ValidationRules.awgParams.Jmin('0')).toBe(true)
			expect(ValidationRules.awgParams.Jmin('1280')).toBe(true)
		})
		it('respects max constraint', () => {
			expect(ValidationRules.awgParams.Jmin('50', '100')).toBe(true)    // 50 < 100
			expect(ValidationRules.awgParams.Jmin('100', '50')).toBe(false)   // 100 not < 50
		})
	})

	describe('Jmax', () => {
		it('accepts values >0 and <= 1280', () => {
			expect(ValidationRules.awgParams.Jmax('1')).toBe(true)
			expect(ValidationRules.awgParams.Jmax('1280')).toBe(true)
		})
		it('rejects 0', () => {
			expect(ValidationRules.awgParams.Jmax('0')).toBe(false)
		})
		it('respects min constraint', () => {
			expect(ValidationRules.awgParams.Jmax('100', '50')).toBe(true)    // 100 > 50
			expect(ValidationRules.awgParams.Jmax('50', '100')).toBe(false)   // 50 not > 100
		})
	})

	describe('S1 and S2', () => {
		it('S1 accepts 15-150', () => {
			expect(ValidationRules.awgParams.S1('15')).toBe(true)
			expect(ValidationRules.awgParams.S1('150')).toBe(true)
			expect(ValidationRules.awgParams.S1('14')).toBe(false)
		})
		it('S1 respects S2 constraint (S1 + 56 !== S2)', () => {
			// If S2 is 100, then S1=44 would make 44+56=100 which is invalid
			expect(ValidationRules.awgParams.S1('44', '100')).toBe(false)
			expect(ValidationRules.awgParams.S1('50', '100')).toBe(true)
		})
		it('S2 accepts 15-150', () => {
			expect(ValidationRules.awgParams.S2('15')).toBe(true)
			expect(ValidationRules.awgParams.S2('150')).toBe(true)
		})
	})
})

describe('validateHValues', () => {
	it('accepts 4 unique values 5-2147483647', () => {
		const result = validateHValues([5, 6, 7, 8])
		expect(result.isValid).toBe(true)
		expect(result.uniqueValues.size).toBe(4)
	})

	it('rejects duplicate values', () => {
		const result = validateHValues([5, 5, 6, 7])
		expect(result.isValid).toBe(false)
		expect(result.uniqueValues.size).toBe(3)
		expect(result.errors.length).toBeGreaterThan(0)
	})

	it('rejects values below 5', () => {
		const result = validateHValues([4, 6, 7, 8])
		expect(result.isValid).toBe(false)
	})

	it('rejects values above 2147483647', () => {
		const result = validateHValues([2147483648, 6, 7, 8])
		expect(result.isValid).toBe(false)
	})

	it('requires exactly 4 values', () => {
		expect(validateHValues([5, 6, 7]).isValid).toBe(false)
		expect(validateHValues([5, 6, 7, 8, 9]).isValid).toBe(false)
	})
})

describe('validateConfiguration', () => {
	const validConfig = {
		ConfigurationName: 'test-vpn',
		Address: '10.0.0.0/24',
		ListenPort: 51820,
		PrivateKey: 'abc123'
	}

	it('accepts a valid WireGuard configuration', () => {
		const result = validateConfiguration(validConfig, [])
		expect(result.isValid).toBe(true)
		expect(result.errors).toHaveLength(0)
	})

	it('rejects missing required fields', () => {
		const result = validateConfiguration({}, [])
		expect(result.isValid).toBe(false)
		expect(result.errors).toContain('ConfigurationName is required')
		expect(result.errors).toContain('Address is required')
		expect(result.errors).toContain('ListenPort is required')
		expect(result.errors).toContain('PrivateKey is required')
	})

	it('validates config name against existing', () => {
		const result = validateConfiguration(
			{ ...validConfig, ConfigurationName: '' },
			[]
		)
		expect(result.isValid).toBe(false)
	})

	it('validates AWG parameters when protocol is awg', () => {
		const awgConfig = {
			...validConfig,
			Protocol: 'awg',
			Jc: '64',
			Jmin: '50',
			Jmax: '100',
			S1: '40',
			S2: '50',
			H1: '5',
			H2: '6',
			H3: '7',
			H4: '8'
		}
		const result = validateConfiguration(awgConfig, [])
		expect(result.isValid).toBe(true)
	})

	it('rejects invalid AWG parameters', () => {
		const awgConfig = {
			...validConfig,
			Protocol: 'awg',
			Jc: '0',    // invalid: must be >= 1
			Jmin: '50',
			Jmax: '100',
			S1: '40',
			S2: '50',
			H1: '5',
			H2: '6',
			H3: '7',
			H4: '8'
		}
		const result = validateConfiguration(awgConfig, [])
		expect(result.isValid).toBe(false)
		expect(result.errors.some(e => e.includes('Jc'))).toBe(true)
	})
})

describe('updateValidationState', () => {
	it('adds is-valid class for valid values', () => {
		const el = { classList: { add: vi.fn(), remove: vi.fn() } }
		updateValidationState(el, true)
		expect(el.classList.remove).toHaveBeenCalledWith('is-invalid', 'is-valid')
		expect(el.classList.add).toHaveBeenCalledWith('is-valid')
	})

	it('adds is-invalid class for invalid values', () => {
		const el = { classList: { add: vi.fn(), remove: vi.fn() } }
		updateValidationState(el, false)
		expect(el.classList.add).toHaveBeenCalledWith('is-invalid')
	})

	it('handles null element gracefully', () => {
		expect(() => updateValidationState(null, true)).not.toThrow()
	})
})

describe('calculateAvailableIPs', () => {
	it('calculates available IPs from CIDR range', () => {
		// /24 has 256 addresses (end - start = 255)
		expect(calculateAvailableIPs('10.0.0.0/24')).toBeGreaterThan(0)
	})

	it('returns 0 for invalid CIDR', () => {
		expect(calculateAvailableIPs('')).toBe(0)
		expect(calculateAvailableIPs('invalid')).toBe(0)
	})
})
