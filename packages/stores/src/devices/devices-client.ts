import { invokeAfterSetup } from 'dash-chat-types';

import { type TopicId } from '../p2panda/types';

export interface IDevicesClient {
	myDeviceGroupTopicId(): Promise<TopicId>;
}

export class DevicesClient implements IDevicesClient {
	myDeviceGroupTopicId(): Promise<TopicId> {
		return invokeAfterSetup('my_device_group_topic');
	}
}
