import './css/dashboard.css'
import 'bootstrap/dist/css/bootstrap.css'
import 'bootstrap-icons/font/bootstrap-icons.css'
import 'animate.css/animate.compat.css'
import '@vuepic/vue-datepicker/dist/main.css'
import {createApp, markRaw} from 'vue'
import { createPinia } from 'pinia'
import App from './App.vue'
import router from './router/router.js'
import {fetchGet} from "@/utilities/fetch.js";
import {DashboardConfigurationStore} from "@/stores/DashboardConfigurationStore.js";

const app = createApp(App)
app.use(router)
const pinia = createPinia();
pinia.use(({ store }) => {
	store.$router = markRaw(router)
})
app.use(pinia)

const localeRes = await fetchGet("/api/locale");
const Locale = localeRes && localeRes.status ? localeRes.data : null;

const store = DashboardConfigurationStore()
store.Locale = Locale;
app.mount('#app')

// Defer Bootstrap JS until after mount so CSS is fully applied first.
// Importing it synchronously at the top forces layout calculation before
// stylesheets have loaded, causing "Layout was forced before the page
// was fully loaded" and potential FOUC.
import('bootstrap/dist/js/bootstrap.js')