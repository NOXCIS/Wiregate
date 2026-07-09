/**
 * Component render test for text/localeText.vue
 *
 * localeText renders the translated string for its `t` prop by delegating to
 * GetLocale().  We mock GetLocale so the test asserts the component's render
 * contract (it displays whatever GetLocale returns) without depending on the
 * DashboardConfiguration store's loaded locale table.
 */
import { describe, expect, it, vi } from 'vitest'
import { mount } from '@vue/test-utils'

// Mock the locale utility BEFORE importing the component under test.
vi.mock('@/utilities/locale.js', () => ({
	GetLocale: (key) => `translated:${key}`
}))

import LocaleText from '@/components/text/localeText.vue'

describe('localeText.vue', () => {
	it('renders the translated text for the given key', () => {
		const wrapper = mount(LocaleText, { props: { t: 'Configuration' } })
		expect(wrapper.text()).toBe('translated:Configuration')
	})

	it('reacts to a changed key prop', async () => {
		const wrapper = mount(LocaleText, { props: { t: 'Peers' } })
		expect(wrapper.text()).toBe('translated:Peers')
		await wrapper.setProps({ t: 'Settings' })
		expect(wrapper.text()).toBe('translated:Settings')
	})
})
