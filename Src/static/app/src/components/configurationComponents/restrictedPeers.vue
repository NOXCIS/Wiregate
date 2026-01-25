<script setup>
import { computed } from 'vue';
import LocaleText from "@/components/text/localeText.vue";

const props = defineProps({
	peers: {
		type: Array,
		default: () => []
	},
	showHeader: {
		type: Boolean,
		default: true
	},
	compact: {
		type: Boolean,
		default: false
	}
});

const emit = defineEmits(['selectPeer', 'unrestrict']);

const restrictedPeers = computed(() => {
	return props.peers.filter(p => p.restricted === true);
});

const formatDate = (dateStr) => {
	if (!dateStr) return 'N/A';
	const date = new Date(dateStr);
	return date.toLocaleDateString() + ' ' + date.toLocaleTimeString();
};
</script>

<template>
<div class="restricted-peers-container">
	<div v-if="showHeader" class="d-flex align-items-center gap-2 mb-3">
		<i class="bi bi-lock-fill text-warning"></i>
		<h5 class="mb-0">
			<LocaleText t="Restricted Peers"></LocaleText>
			<span class="badge bg-warning text-dark ms-2">{{ restrictedPeers.length }}</span>
		</h5>
	</div>
	
	<div v-if="restrictedPeers.length === 0" class="text-muted text-center py-3">
		<i class="bi bi-check-circle me-2"></i>
		<LocaleText t="No restricted peers"></LocaleText>
	</div>
	
	<div v-else class="restricted-peers-list">
		<div 
			v-for="peer in restrictedPeers" 
			:key="peer.id"
			class="card rounded-3 mb-2 border-warning"
			:class="{ 'card-compact': compact }"
		>
			<div class="card-body" :class="{ 'py-2': compact }">
				<div class="d-flex align-items-center gap-3">
					<div class="flex-grow-1">
						<div class="d-flex align-items-center gap-2">
							<i class="bi bi-lock-fill text-warning"></i>
							<strong>{{ peer.name || 'Untitled Peer' }}</strong>
						</div>
						<small class="text-muted d-block" v-if="!compact">
							<samp>{{ peer.id }}</samp>
						</small>
						<small class="text-muted d-block" v-if="!compact && peer.allowed_ip">
							<LocaleText t="Allowed IPs"></LocaleText>: {{ peer.allowed_ip }}
						</small>
					</div>
					<div class="d-flex gap-2">
						<button 
							v-if="!compact"
							class="btn btn-sm btn-outline-secondary"
							@click="emit('selectPeer', peer)"
							:title="$t ? $t('View Details') : 'View Details'"
						>
							<i class="bi bi-eye"></i>
						</button>
						<button 
							class="btn btn-sm btn-outline-success"
							@click="emit('unrestrict', peer)"
							:title="$t ? $t('Unrestrict') : 'Unrestrict'"
						>
							<i class="bi bi-unlock"></i>
						</button>
					</div>
				</div>
			</div>
		</div>
	</div>
</div>
</template>

<style scoped>
.restricted-peers-container {
	width: 100%;
}

.card-compact .card-body {
	padding: 0.5rem 0.75rem;
}

.restricted-peers-list .card {
	transition: all 0.2s ease;
}

.restricted-peers-list .card:hover {
	box-shadow: 0 0.125rem 0.25rem rgba(0, 0, 0, 0.075);
}
</style>