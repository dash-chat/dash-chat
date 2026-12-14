/** Whether a requester can send messages before the request is accepted.
 *  Every step declared with `itPreAccept` is the spec for that behavior. */
export const PRE_ACCEPT_MESSAGING = true;

/** `it` for a step that specifies pre-accept messaging: kept in the spec, and
 *  skipped only while the feature is disabled. */
export const itPreAccept = PRE_ACCEPT_MESSAGING ? it : it.skip;
