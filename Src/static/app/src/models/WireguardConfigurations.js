import {fetchGet} from "@/utilities/fetch.js";
import {API} from "@/utilities/apiRoutes.js";

export class WireguardConfigurations{
	Configurations = undefined;
	constructor() {
		this.Configurations = undefined
	}
	async initialization(){
		await this.getConfigurations()
	}
	

	async getConfigurations(){
		await fetchGet(API.getConfigurations, {}, (res) => {
			if (res.status)  this.Configurations = res.data
		});
	}
}