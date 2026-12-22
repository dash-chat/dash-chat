export type VerifyingKey = string;
export type Hash = string;
export type LogId = string;
export type TopicId = string;
export type ChatId = TopicId;
export type DeviceId = VerifyingKey;
export type AgentId = VerifyingKey;

export type EntryId = string & { readonly __brand: 'EntryId' };
export type VersionId = string & { readonly __brand: 'VersionId' };
export type MessageId = EntryId & { readonly __message: true };
