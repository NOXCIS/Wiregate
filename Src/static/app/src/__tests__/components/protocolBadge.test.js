/**
 * Component render tests for protocolBadge.vue
 *
 * A small, prop-driven presentational component: it renders a WireGuard /
 * AmneziaWG badge depending on `protocol`, plus an optional Tor badge, and
 * hides the trailing "Configuration"/"Proxy" LocaleText when `mini` is set.
 *
 * The child <LocaleText> is stubbed so these tests stay pure render tests with
 * no dependency on the locale store.
 */
import { describe, expect, it } from 'vitest'
import { mount } from '@vue/test-utils'
import ProtocolBadge from '@/components/protocolBadge.vue'

// Stub LocaleText to a predictable span so we can assert on the trailing label
// without pulling in the DashboardConfiguration store.
const LocaleTextStub = {
	name: 'LocaleText',
	props: ['t'],
	template: '<span class="locale-stub">{{ t }}</span>'
}

function mountBadge(props) {
	return mount(ProtocolBadge, {
		props,
		global: {
			stubs: { LocaleText: LocaleTextStub }
		}
	})
}

describe('protocolBadge.vue', () => {
	it('renders the WireGuard badge for protocol="wg"', () => {
		const wrapper = mountBadge({ protocol: 'wg' })
		expect(wrapper.text()).toContain('WireGuard')
		expect(wrapper.find('.wireguardBg').exists()).toBe(true)
		expect(wrapper.find('.amneziawgBg').exists()).toBe(false)
	})

	it('renders the AmneziaWG badge for protocol="awg"', () => {
		const wrapper = mountBadge({ protocol: 'awg' })
		expect(wrapper.text()).toContain('AmneziaWG')
		expect(wrapper.find('.amneziawgBg').exists()).toBe(true)
		expect(wrapper.find('.wireguardBg').exists()).toBe(false)
	})

	it('renders no protocol badge for an unknown protocol', () => {
		const wrapper = mountBadge({ protocol: 'mystery' })
		expect(wrapper.find('.wireguardBg').exists()).toBe(false)
		expect(wrapper.find('.amneziawgBg').exists()).toBe(false)
	})

	it('renders the Tor badge only when hasTor is true', () => {
		const withTor = mountBadge({ protocol: 'wg', hasTor: true })
		expect(withTor.find('.torBg').exists()).toBe(true)
		expect(withTor.text()).toContain('Tor')

		const withoutTor = mountBadge({ protocol: 'wg', hasTor: false })
		expect(withoutTor.find('.torBg').exists()).toBe(false)
	})

	it('shows the "Configuration" label in full mode', () => {
		const wrapper = mountBadge({ protocol: 'wg', mini: false })
		expect(wrapper.findComponent(LocaleTextStub).exists()).toBe(true)
		expect(wrapper.text()).toContain('Configuration')
	})

	it('hides the trailing label in mini mode', () => {
		const wrapper = mountBadge({ protocol: 'wg', mini: true })
		expect(wrapper.findComponent(LocaleTextStub).exists()).toBe(false)
		// The protocol name is still shown, just not the "Configuration" suffix.
		expect(wrapper.text()).toContain('WireGuard')
		expect(wrapper.text()).not.toContain('Configuration')
	})
})
