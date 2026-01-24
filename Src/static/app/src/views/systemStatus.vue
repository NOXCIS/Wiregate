<script setup>
import {computed, onBeforeUnmount, onMounted, ref, watch} from "vue";
import {fetchGet} from "@/utilities/fetch.js";
import LocaleText from "@/components/text/localeText.vue";
import CpuCore from "@/components/systemStatusComponents/cpuCore.vue";
import StorageMount from "@/components/systemStatusComponents/storageMount.vue";
import Process from "@/components/systemStatusComponents/process.vue";
import {DashboardConfigurationStore} from "@/stores/DashboardConfigurationStore.js";
import {wsManager} from "@/utilities/websocket.js";

const dashboardStore = DashboardConfigurationStore()
const data = computed(() => {
	return dashboardStore.SystemStatus
})
let interval = null;
let wsUnsubscribe = null;
const useWebSocket = ref(true); // Try WebSocket first
import {
	Chart,
	LineElement,
	BarElement,
	BarController,
	LineController,
	LinearScale,
	Legend,
	Title,
	Tooltip,
	CategoryScale,
	PointElement,
	Filler
} from 'chart.js';
import {Line} from "vue-chartjs";
import dayjs from "dayjs";
import {GetLocale} from "@/utilities/locale.js";
Chart.register(
	LineElement,
	BarElement,
	BarController,
	LineController,
	LinearScale,
	Legend,
	Title,
	Tooltip,
	CategoryScale,
	PointElement,
	Filler
);

function transformApiData(apiData) {
	return {
		CPU: apiData.cpu || {},
		Memory: {
			VirtualMemory: apiData.memory.virtual_memory || {},
			SwapMemory: apiData.memory.swap_memory || {}
		},
		Disks: apiData.disk
			? Object.keys(apiData.disk).map(mountPoint => ({
				mountPoint,
				...apiData.disk[mountPoint]
			}))
			: [],
		NetworkInterfaces: apiData.network
			? Object.fromEntries(
				Object.entries(apiData.network).map(([key, stats]) => [
					key,
					{
						bytes_sent: stats.byte_sent,
						bytes_recv: stats.byte_recv
					}
				])
			)
			: {},
		Processes: apiData.process || {}
	};
}

// Transform WebSocket data format to match expected structure
function transformWebSocketData(wsData) {
	return {
		CPU: wsData.CPU || {},
		Memory: wsData.Memory || {},
		Disks: [], // WebSocket doesn't send disk data - will be fetched via HTTP
		NetworkInterfaces: wsData.NetworkInterfaces || {},
		Processes: {} // WebSocket doesn't send process data - will be fetched via HTTP
	}
}

// Handle WebSocket system status update
const handleWebSocketUpdate = (wsData) => {
	const transformedData = transformWebSocketData(wsData)
	historicalChartTimestamp.value.push(dayjs().format("HH:mm:ss A"))
	
	// Update CPU data
	if (transformedData.CPU.cpu_percent !== undefined) {
		historicalCpuUsage.value.push(transformedData.CPU.cpu_percent)
	}
	
	// Update memory data
	if (transformedData.Memory.VirtualMemory?.percent !== undefined) {
		historicalVirtualMemoryUsage.value.push(transformedData.Memory.VirtualMemory.percent)
	}
	if (transformedData.Memory.SwapMemory?.percent !== undefined) {
		historicalSwapMemoryUsage.value.push(transformedData.Memory.SwapMemory.percent)
	} else {
		historicalSwapMemoryUsage.value.push(0)
	}
	
	// Update network data
	if (Object.keys(transformedData.NetworkInterfaces).length > 0) {
		historicalNetworkData.value.bytes_recv.push(
			Object.values(transformedData.NetworkInterfaces)
				.map(x => x.bytes_recv || 0)
				.reduce((sum, current) => sum + current, 0)
		)
		historicalNetworkData.value.bytes_sent.push(
			Object.values(transformedData.NetworkInterfaces)
				.map(x => x.bytes_sent || 0)
				.reduce((sum, current) => sum + current, 0)
		)
		
		// Calculate speed
		if (historicalNetworkData.value.bytes_recv.length >= 2) {
			let bytes_recv_diff = historicalNetworkData.value.bytes_recv[historicalNetworkData.value.bytes_recv.length - 1] - historicalNetworkData.value.bytes_recv[historicalNetworkData.value.bytes_recv.length - 2]
			let bytes_sent_diff = historicalNetworkData.value.bytes_sent[historicalNetworkData.value.bytes_sent.length - 1] - historicalNetworkData.value.bytes_sent[historicalNetworkData.value.bytes_sent.length - 2]
			historicalNetworkSpeed.value.bytes_recv.push(Math.round((bytes_recv_diff / 1024000 + Number.EPSILON) * 10000) / 10000)
			historicalNetworkSpeed.value.bytes_sent.push(Math.round((bytes_sent_diff / 1024000 + Number.EPSILON) * 10000) / 10000)
		} else {
			historicalNetworkSpeed.value.bytes_recv.push(0)
			historicalNetworkSpeed.value.bytes_sent.push(0)
		}
	}
	
	// Merge with existing data (keep disk and process data from HTTP)
	dashboardStore.SystemStatus = {
		...dashboardStore.SystemStatus,
		CPU: transformedData.CPU.cpu_percent !== undefined ? transformedData.CPU : (dashboardStore.SystemStatus?.CPU || {}),
		Memory: transformedData.Memory.VirtualMemory ? transformedData.Memory : (dashboardStore.SystemStatus?.Memory || {}),
		NetworkInterfaces: Object.keys(transformedData.NetworkInterfaces).length > 0 ? transformedData.NetworkInterfaces : (dashboardStore.SystemStatus?.NetworkInterfaces || {}),
		// Preserve Disks and Processes from existing data, or initialize as empty if they don't exist
		Disks: dashboardStore.SystemStatus?.Disks || [],
		Processes: dashboardStore.SystemStatus?.Processes || {}
	}
}

// Subscribe to WebSocket system status channel
const subscribeWebSocket = () => {
	wsUnsubscribe = wsManager.subscribe('system_status', handleWebSocketUpdate)
}

// Start polling fallback
const startPollingFallback = () => {
	if (interval) return // Already polling
	
	console.log('System Status: Using polling fallback')
	useWebSocket.value = false
	interval = setInterval(() => {
		getData()
	}, 5000)
	// Register interval with dashboard store
	dashboardStore.registerInterval(interval)
}

// Stop polling
const stopPolling = () => {
	if (interval) {
		dashboardStore.unregisterInterval(interval)
		clearInterval(interval)
		interval = null
	}
}

onMounted(() => {
	// Initial data fetch via HTTP (includes disk and process data)
	getData()
	
	// Initialize WebSocket state listener
	dashboardStore.initWebSocketStateListener()
	
	// Try WebSocket first
	subscribeWebSocket()
	
	// Watch WebSocket connection state - fallback to polling if disconnected
	watch(() => dashboardStore.webSocketState, (newState) => {
		if (newState === 'disconnected' && useWebSocket.value) {
			// Give WebSocket time to reconnect before falling back
			setTimeout(() => {
				if (dashboardStore.webSocketState === 'disconnected') {
					startPollingFallback()
				}
			}, 5000)
		} else if (newState === 'connected') {
			// WebSocket connected - stop polling if running
			stopPolling()
			useWebSocket.value = true
		}
	}, { immediate: true })
	
	// Also poll for disk and process data every 10 seconds (not available via WebSocket)
	const diskProcessInterval = setInterval(() => {
		fetchGet("/api/systemStatus", {}, (res) => {
			if (res.status && res.data) {
				const transformedData = transformApiData(res.data)
				if (dashboardStore.SystemStatus) {
					dashboardStore.SystemStatus.Disks = transformedData.Disks
					dashboardStore.SystemStatus.Processes = transformedData.Processes
				}
			}
		})
	}, 10000)
	dashboardStore.registerInterval(diskProcessInterval)
})

onBeforeUnmount(() => {
	// Unsubscribe from WebSocket
	if (wsUnsubscribe) {
		wsUnsubscribe()
		wsUnsubscribe = null
	}
	// Stop polling
	stopPolling()
})

const historicalChartTimestamp = ref([])
const historicalCpuUsage = ref([])
const historicalVirtualMemoryUsage = ref([])
const historicalSwapMemoryUsage = ref([])
const historicalNetworkData = ref({
	bytes_recv: [],
	bytes_sent: []
})
const historicalNetworkSpeed = ref({
	bytes_recv: [],
	bytes_sent: []
})

const getData = () => {
	fetchGet("/api/systemStatus", {}, (res) => {
		if (res.status === false) {
			if (interval) {
				clearInterval(interval)
				setTimeout(() => {
					getData()
					interval = setInterval(() => {
						getData()
					}, 5000)
				}, 5000)
			}
			return
		}
		
		const transformedData = transformApiData(res.data)
		historicalChartTimestamp.value.push(dayjs().format("HH:mm:ss A"))
		dashboardStore.SystemStatus = transformedData
		historicalCpuUsage.value.push(transformedData.CPU.cpu_percent)
		historicalVirtualMemoryUsage.value.push(transformedData.Memory.VirtualMemory.percent)
		historicalSwapMemoryUsage.value.push(
			transformedData.Memory.SwapMemory ? transformedData.Memory.SwapMemory.percent : 0
		)

		historicalNetworkData.value.bytes_recv.push(
			Object.values(transformedData.NetworkInterfaces)
				.map(x => x.bytes_recv)
				.reduce((sum, current) => sum + current, 0)
		)
		historicalNetworkData.value.bytes_sent.push(
			Object.values(transformedData.NetworkInterfaces)
				.map(x => x.bytes_sent)
				.reduce((sum, current) => sum + current, 0)
		)

		if (historicalNetworkData.value.bytes_recv.length === 1 && historicalNetworkData.value.bytes_sent.length === 1){
			historicalNetworkSpeed.value.bytes_recv.push(0)
			historicalNetworkSpeed.value.bytes_sent.push(0)
		}else{
			let bytes_recv_diff = historicalNetworkData.value.bytes_recv[historicalNetworkData.value.bytes_recv.length - 1] - historicalNetworkData.value.bytes_recv[historicalNetworkData.value.bytes_recv.length - 2]
			let bytes_sent_diff = historicalNetworkData.value.bytes_sent[historicalNetworkData.value.bytes_sent.length - 1] - historicalNetworkData.value.bytes_sent[historicalNetworkData.value.bytes_sent.length - 2]
			historicalNetworkSpeed.value.bytes_recv.push(Math.round((bytes_recv_diff / 1024000 + Number.EPSILON) * 10000) / 10000)
			historicalNetworkSpeed.value.bytes_sent.push(Math.round((bytes_sent_diff / 1024000 + Number.EPSILON) * 10000) / 10000)
		}
		
	})
}

const chartOption = computed(() => {
	return {
		responsive: true,
		plugins: {
			legend: {
				display: true
			},
			tooltip: {
				callbacks: {
					label: (tooltipItem) => {
						return `${tooltipItem.formattedValue}%`
					}
				}
			}
		},
		scales: {
			x: {
				ticks: {
					display: false,
				},
				grid: {
					display: false
				},
			},
			y:{
				ticks: {
					callback: (val, index) => {
						return `${val}%`
					}
				},
				grid: {
					display: false
				},
			}
		}
	}
})
const networkSpeedChartOption = computed(() => {
	return {
		responsive: true,
		plugins: {
			legend: {
				display: true
			},
			tooltip: {
				callbacks: {
					label: (tooltipItem) => {
						return `${tooltipItem.formattedValue} MB/s`
					}
				}
			}
		},
		scales: {
			x: {
				ticks: {
					display: false,
				},
				grid: {
					display: false
				},
			},
			y:{
				ticks: {
					callback: (val, index) => {
						return `${val} MB/s`
					}
				},
				grid: {
					display: false
				},
			}
		}
	}
})
const cpuHistoricalChartData = computed(() => {
	return {
		labels: [...historicalChartTimestamp.value],
		datasets: [
			{
				label: GetLocale('CPU Usage'),
				data: [...historicalCpuUsage.value],
				fill: 'start',
				backgroundColor: '#0d6efd90',
				borderColor: '#0d6efd',
				tension: 0,
				pointRadius: 2,
				borderWidth: 1,
			}
		]
	}
})

const memoryHistoricalChartData = computed(() => {
	return {
		labels: [...historicalChartTimestamp.value],
		datasets: [
			{
				label: GetLocale('Memory Usage'),
				data: [...historicalVirtualMemoryUsage.value],
				fill: 1,
				borderColor: '#0dcaf0',
				backgroundColor: '#0dcaf090',
				tension: 0,
				pointRadius: 2,
				borderWidth: 1,
			},
			{
				label: GetLocale('Swap Memory Usage'),
				data: [...historicalSwapMemoryUsage.value],
				fill: 'start',
				backgroundColor: '#ffc10790',
				borderColor: '#ffc107',
				tension: 0,
				pointRadius: 2,
				borderWidth: 1,
			}
		]
	}
})

const networkSpeedHistoricalChartData = computed(() => {
	return {
		labels: [...historicalChartTimestamp.value],
		datasets: [
			{
				label: GetLocale('Real Time Received Data Usage'),
				data: [...historicalNetworkSpeed.value.bytes_recv],
				fill: 'origin',
				borderColor: '#0dcaf0',
				backgroundColor: '#0dcaf090',
				tension: 0,
				pointRadius: 2,
				borderWidth: 1,
			},
			{
				label: GetLocale('Real Time Sent Data Usage'),
				data: [...historicalNetworkSpeed.value.bytes_sent],
				fill: 'origin',
				backgroundColor: '#ffc10790',
				borderColor: '#ffc107',
				tension: 0,
				pointRadius: 2,
				borderWidth: 1,
			}
		]
	}
})
</script>

<template>
<div class="mt-md-5 mt-3 text-body">
	<div class="container-fluid px-lg-4">
		<h3 class="mb-3 text-body">
			<LocaleText t="System Status"></LocaleText>
		</h3>
		<div class="row g-2 mb-2">
	<div class="col-sm-6">
		<div class="card rounded-3 h-100 shadow">
			<div class="card-body p-4">
				<div class="d-flex flex-column gap-3">
					<div class="d-flex flex-column gap-3" style="height: 130px">
						<div class="d-flex align-items-center">
							<h3 class="text-muted mb-0">
								<i class="bi bi-cpu-fill me-2"></i>
								<LocaleText t="CPU"></LocaleText>
							</h3>
							<h3 class="ms-auto mb-0">
								<span v-if="data">
									{{ data.CPU.cpu_percent }}%
								</span>
								<span v-else class="spinner-border"></span>
							</h3>
						</div>
						<div class="progress" role="progressbar" style="height: 10px">
							<div class="progress-bar" :style="{width: `${data?.CPU.cpu_percent}%` }"></div>
						</div>
						<div class="d-flex gap-1">
							<CpuCore
								v-for="(cpu, count) in data?.CPU.cpu_percent_per_cpu"
								:square="true"
								:key="count"
								:align="(count + 1) > Math.round(data?.CPU.cpu_percent_per_cpu.length / 2)"
								:core_number="count" :percentage="cpu"
							></CpuCore>
						</div>
					</div>
					<Line
						:options="chartOption"
						:data="cpuHistoricalChartData"
						style="width: 100%; height: 200px; max-height: 200px"
					></Line>
					<div class="d-flex align-items-center">
						<h5 class="mb-0">
							<LocaleText t="Processes"></LocaleText>
						</h5>
						<h6 class="mb-0 ms-auto text-muted">
							<small>
								<LocaleText t="CPU Usage"></LocaleText>
							</small>
						</h6>
						
					</div>
					<hr class="my-1">
					<div class="position-relative">
						<TransitionGroup name="process">
							<Process
								:key="p.pid"
								:cpu="true"
								:process="p" v-for="p in data?.Processes.cpu_top_10"></Process>
						</TransitionGroup>
					</div>
				</div>
			</div>
		</div>
	</div>
	<div class="col-sm-6">
		<div class="card rounded-3 h-100 shadow">
			<div class="card-body p-4">
				<div class="d-flex flex-column gap-3">
					<div class="d-flex flex-column gap-3" style="height: 130px">
						<div class="d-flex align-items-center">
							<h3 class="text-muted">
								<i class="bi bi-memory me-2"></i>
								<LocaleText t="Memory"></LocaleText>
							</h3>
							<h3 class="ms-auto">
								<span v-if="data">
									{{ data?.Memory.VirtualMemory.percent }}%
								</span>
								<span v-else class="spinner-border"></span>
							</h3>
						</div>
						<div class="progress" role="progressbar" style="height: 10px">
							<div class="progress-bar bg-info" :style="{width: `${data?.Memory.VirtualMemory.percent}%` }"></div>
						</div>
						<div class="d-flex align-items-center">
							<h6 class="mb-0">Swap Memory</h6>
							<h6 class="mb-0 ms-auto">{{data?.Memory.SwapMemory.percent}}%</h6>
						</div>
						<div class="progress" role="progressbar" style="height: 10px">
							<div class="progress-bar bg-info-subtle" :style="{width: `${data?.Memory.SwapMemory.percent}%` }"></div>
						</div>
					</div>
					<Line
						:options="chartOption"
						:data="memoryHistoricalChartData"
						style="width: 100%; height: 200px; max-height: 200px"
					></Line>
					<div class="d-flex align-items-center">
						<h5 class="mb-0">
							<LocaleText t="Processes"></LocaleText>
						</h5>
						<h6 class="mb-0 ms-auto text-muted">
							<small>
								<LocaleText t="Memory Usage"></LocaleText>
							</small>
						</h6>

					</div>
					<hr class="my-1">
					<div class="position-relative">
						<TransitionGroup name="process">
							<Process
								:key="p.pid"
								:process="p" v-for="p in data?.Processes.memory_top_10">
							</Process>
						</TransitionGroup>
					</div>
				</div>
			</div>
		</div>
	</div>
	<div class="col-sm-12">
		<div class="card rounded-3 h-100 shadow">
			<div class="card-body p-4 d-flex gap-3 flex-column">
				<div class="d-flex align-items-center gap-3">
					<h3 class="text-muted mb-0">
						<i class="bi bi-ethernet me-2"></i>
						<LocaleText t="Network"></LocaleText>
					</h3>
					
					<h3 class="ms-auto mb-0">
						<span v-if="data">
							<LocaleText :t="Object.keys(data.NetworkInterfaces).length + ' Interface' + (Object.keys(data.NetworkInterfaces).length > 1 ? 's':'')"></LocaleText>
						</span>
						<span v-else class="spinner-border"></span>
					</h3>
				</div>
				<div>
					<h5 class="mb-0 text-end" v-if="data">
						<span class="text-info">
								<i class="bi bi-arrow-down"></i>
								{{ historicalNetworkSpeed.bytes_recv[historicalNetworkSpeed.bytes_recv.length - 1] }} MB/s
							</span>
						<span class="text-warning">
								<i class="bi bi-arrow-up"></i>
								{{ historicalNetworkSpeed.bytes_sent[historicalNetworkSpeed.bytes_sent.length - 1] }} MB/s
							</span>
					</h5>
				</div>
				<Line
					:options="networkSpeedChartOption"
					:data="networkSpeedHistoricalChartData"
					style="width: 100%; height: 300px; max-height: 300px"
				></Line>
				<div v-if="data" class="row g-3">
					<div v-for="key in Object.keys(data.NetworkInterfaces).sort()"
					     class="col-sm-6 fadeIn">
						<div class="d-flex mb-2">
							<h6 class="mb-0">
								<samp>{{key}}</samp>
							</h6>
							<h6 class="mb-0 ms-auto d-flex gap-2">
								<span class="text-info">
									<i class="bi bi-arrow-down"></i>
									{{ Math.round((data.NetworkInterfaces[key].bytes_recv / 1024000000 + Number.EPSILON) * 10000) / 10000}} GB
								</span>
								<span class="text-warning">
									<i class="bi bi-arrow-up"></i>
									{{ Math.round((data.NetworkInterfaces[key].bytes_sent / 1024000000 + Number.EPSILON) * 10000) / 10000}} GB
								</span>

							</h6>
						</div>
						<div class="progress" role="progressbar" style="height: 10px">
							<div class="progress-bar bg-info"
							     v-if="data.NetworkInterfaces[key].bytes_recv > 0"
							     :style="{width: `${(data.NetworkInterfaces[key].bytes_recv / (data.NetworkInterfaces[key].bytes_sent + data.NetworkInterfaces[key].bytes_recv)) * 100}%` }"></div>
							<div class="progress-bar bg-warning"
							     v-if="data.NetworkInterfaces[key].bytes_sent > 0"
							     :style="{width: `${(data.NetworkInterfaces[key].bytes_sent / (data.NetworkInterfaces[key].bytes_sent + data.NetworkInterfaces[key].bytes_recv)) * 100}%` }"></div>
						</div>
					</div>
				</div>
			</div>
		</div>
	</div>
	<div class="col-sm-12">
		<div class="card rounded-3 h-100 shadow">
			<div class="card-body p-4 d-flex gap-3 flex-column">
				<div class="d-flex align-items-center">
					<h3 class="text-muted mb-0">
						<i class="bi bi-device-ssd-fill me-2"></i>
						<LocaleText t="Storage"></LocaleText>
					</h3>
					<h3 class="ms-auto mb-0">
							<span v-if="data && data.Disks">
								<LocaleText :t="data.Disks.length + ' Partition' + (data.Disks.length > 1 ? 's':'')"></LocaleText>
							</span>
							<span v-else class="spinner-border"></span>
					</h3>
				</div>
				<div class="row g-3">
					<div v-for="disk in (data?.Disks || [])" class="col-sm-6 fadeIn"
					     v-if="data && data.Disks">
						<div class="d-flex mb-2">
							<h6 class="mb-0">
								<samp>{{disk.mountPoint}}</samp>
							</h6>
							<h6 class="mb-0 ms-auto d-flex gap-2">
								<span class="text-success">
									{{ Math.round((disk.used / 1024000000 + Number.EPSILON) * 100) / 100}} / {{ Math.round((disk.total / 1024000000 + Number.EPSILON) * 100) / 100}} GB Used
								</span>
							</h6>
						</div>
						<div class="progress" role="progressbar" style="height: 20px">
							<div class="progress-bar bg-success"
							     :style="{width: `${disk.percent}%`}">
								{{ disk.percent }}%
							</div>
						</div>
					</div>
				</div>
			</div>
		</div>
	</div>
		</div>
	</div>
</div>
</template>

<style scoped>
.process-move, /* apply transition to moving elements */
.process-enter-active,
.process-leave-active {
	transition: all 0.5s cubic-bezier(0.42, 0, 0.22, 1.0);
}

.process-enter-from,
.process-leave-to {
	opacity: 0;
	transform: scale(0.9);
}

.process-leave-active {
	position: absolute;
	width: 100%;
}

.progress-bar {
	width: 0;
	transition: all 1s cubic-bezier(0.42, 0, 0.22, 1.0);
}

.fadeIn{
	opacity: 0;
	animation: fadeIn 0.5s forwards cubic-bezier(0.42, 0, 0.22, 1.0);
}

@keyframes fadeIn {
	from {
		opacity: 0;
		transform: translateY(30px);
	}
	to{
		opacity: 1;
		transform: translateY(0px);
	}
}
</style>