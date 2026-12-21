import type { AgentId, DeviceId } from './ids';

export interface Me {
	agentId: AgentId;
	deviceId: DeviceId;
}

export type Agents = Record<AgentId, { devices: DeviceId[] }>;
