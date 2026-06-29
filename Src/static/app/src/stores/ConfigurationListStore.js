import { defineStore } from "pinia";

// Persisted UI preferences for the configuration list view. localStorage access
// is owned here (mirroring DashboardConfigurationStore) so components read and
// write these preferences through the store instead of touching
// window.localStorage directly.

const SORT_KEY = 'ConfigurationListSort';
const BADGES_KEY = 'ConfigurationListShowProtocolBadges';

const DEFAULT_SORT = { key: 'Name', order: 'asc' };

export const ConfigurationListStore = defineStore('ConfigurationListStore', {
	state: () => {
		let currentSort = { ...DEFAULT_SORT };
		const storedSort = window.localStorage.getItem(SORT_KEY);
		if (storedSort !== null) {
			try {
				currentSort = JSON.parse(storedSort);
			} catch (e) {
				currentSort = { ...DEFAULT_SORT };
			}
		} else {
			window.localStorage.setItem(SORT_KEY, JSON.stringify(currentSort));
		}

		let showProtocolBadges = true;
		const storedBadges = window.localStorage.getItem(BADGES_KEY);
		if (storedBadges !== null) {
			try {
				showProtocolBadges = JSON.parse(storedBadges);
			} catch (e) {
				showProtocolBadges = true;
			}
		}

		return { currentSort, showProtocolBadges };
	},
	actions: {
		persistSort() {
			window.localStorage.setItem(SORT_KEY, JSON.stringify(this.currentSort));
		},
		// Toggle direction when re-selecting the active key, otherwise switch key.
		updateSort(key) {
			if (this.currentSort.key === key) {
				this.currentSort.order = this.currentSort.order === 'asc' ? 'desc' : 'asc';
			} else {
				this.currentSort.key = key;
			}
			this.persistSort();
		},
		toggleProtocolBadges() {
			this.showProtocolBadges = !this.showProtocolBadges;
			window.localStorage.setItem(BADGES_KEY, JSON.stringify(this.showProtocolBadges));
		}
	}
});
