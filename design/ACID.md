# ACID and replay: known gaps

Status: findings from a review of the pre-accept work (contact requests,
preaccept logs, acceptance, replay into the settled space). Six are fixed;
the rest are open and listed here so they are not lost.

## What "ACID / replay safe" means here

The node keeps derived state in several places: the projection
(`OpProjection`), the local store, the op store, p2panda's own stores, and the
frontend's stores. An operation is acknowledged as processed once
`Node::process_app` returns. From that follow the properties each item below
is checked against:

- **Rebuildable.** Reducing every stored operation again, in any order the
  logs allow, gives the same projection. Nothing in it comes from wall-clock
  time, from local state that operations do not carry, or from the order in
  which topics happened to sync.
- **Idempotent.** Reducing or processing the same operation twice changes
  nothing the second time.
- **Resumable.** A side effect that follows from an operation (publishing,
  joining a space, admitting someone) either finishes before the operation is
  acknowledged, or is found unfinished and run again at startup.
- **Atomic.** State that has to change together changes in one transaction,
  or the half-done state is one of the resumable ones.

## Fixed

### 1. Completing an acceptance was a one-shot

Joining the direct chat space and recording the contact (`AddContact`) ran
in a task spawned while processing the accepting
operation. A crash after the operation was acknowledged left the projection
"accepted" with no contact and no joined space, and nothing ran it again.

Now `Node::complete_accepted_request` follows from the projection's
`DirectChatAccepted` event, is serialised, and returns early when the contact
is recorded. `initialize_stored_topics` starts it for every accepted chat
whose contact is not recorded yet. Recording the contact is the marker that it
is done.

Still open on the acceptor's side: `create_direct_chat_space` adds the member
and then demotes ourselves in two steps, and already carries a `TODO(ACID)`.
An acceptor that stops between creating the space and publishing the
acceptance that names it creates another space on the next try, and the first
is left unused.

### 1b. Answering crossed requests was a one-shot

When two requests cross, the one of the two nodes who answers accepts the
other's request in a task spawned while processing the second request. A
crash before that task published its acceptance left both requests
unanswered. Both frontends hide a request that crossed their own, so nobody
could accept by hand either, until the requests expired.

Now `initialize_stored_topics` runs `Node::answer_crossed_requests_with` for
every peer whose request is not accepted yet, which starts the acceptance
again where it is ours to make. `accept_contact` also refuses to create a
space for a crossed request that is the peer's to answer, so the two can not
both create one.

This is one more startup pass next to completing an acceptance (item 1), the
preaccept replay and the profile push. They all have the same shape (find
what the projection says is owed, run it again), and may be worth folding
into one startup remedy.

### 2. Delete-for-me was undone by replay

Tombstones are keyed by operation hash. A message deleted while it only sat in
a preaccept log came back when its author republished it into the space: the
copy has the same reference and a new hash.

Now tombstones are stored by operation reference (`reference_tombstones`), so
one covers every copy of the operation, whenever each is processed. A
delete-for-me also covers a message this device has not received yet.

### 3. Own preaccept operations depended on reduce order

Only our own contact request registered the pending chat of a preaccept
operation. Reduced before the request (a rebuild, or the push extension's import), our
own preaccept operations were rejected as invalid, for good.

Now `claim_preaccept_chat` registers the chat for our own operations as it
does for the peer's.

### 4. A peer's preaccept operation could take the row of our request

`contact_requests` was keyed by `(peer, chat)`, with the chat id named by the
request and by every preaccept operation. A preaccept operation from the peer
that named *our* id, reduced before our own request, inserted the row with the
peer as requester, and our request then had no row to be dated in.

Now nothing names an id for the pending chat: both sides derive it from the
two device ids (`pending_direct_chat_id`), and `contact_requests` is keyed by
`(peer, requester)`.

### 5. More than one request per `(peer, requester)` was ambiguous

A peer could send two requests naming different ids, or a preaccept operation
naming another id than its request, which left several dated rows and no
order to read them in.

Now there is one row per `(peer, requester)`.

## Open

### 6. First settlement wins, so settlement depends on arrival order

`accept_direct_chat` is `INSERT OR IGNORE`. An acceptance settles on the
space it names, and so does the `AddContact` that records the contact. An
acceptor only ever names one space, but a peer can send two acceptances
naming different ones, and a rebuild that reduces them in another order can
then settle on a different space than the live run did.

### 7. Replay can publish a duplicate

`replay_preaccept` knows an operation is replayed once its copy has been
processed (its reference is in `op_references`). A crash between publishing
the copy and processing it publishes it again on the next start. Chat
operations are not de-duplicated against each other, so the message shows
twice.

### 8. `forget_preaccept_logs` writes the projection outside `reduce`

Whether everything is replayed is decided from a snapshot, then the
`preaccept_logs` rows are deleted. A peer operation reduced in between loses
its row and is not read until another operation arrives in that log.

### 9. A chat id can be claimed in the wrong order

An acceptance may not name a space known as a group chat, but
`mark_group_as_group_chat` does not refuse one known as a direct chat. A peer
whose acceptance names a group's id as the space of our direct chat, before
we reduce the group's `IntroduceAgents`, wins. A rebuild in the other order
gives a different projection.

### 10. The requested-inbox row is written after the contact is established

In `add_contact`, publishing our request awaits its processing. When that
request completes a crossing and we are the one who answers, our acceptance
starts in the background right then. It can establish the contact (and remove
the requested inbox rows) before `add_contact` adds its own row, which then
survives until it expires. `PendingContactRequest` can be published after the
contact exists, too.

### 11. A republished message notifies again

OS notifications are de-duplicated by operation hash
(`src-tauri/src/notifications`). A replayed preaccept message has a new hash,
so a message already seen notifies a second time after acceptance. Keying on
the operation reference would fix it.

### 12. Concurrent refetches can drop an operation in the frontend

`logs-store.ts` and `direct-chat-store.ts` refetch a log on a new operation
and keep the result when its length differs. A stale, shorter fetch that
resolves last replaces a longer one, and later operations are appended by
sequence number without a refetch. The replay burst into a space just joined
has exactly this shape.

## Open: TODOs from the review of PR 718

These come from the review comments on the p2panda spaces refactor
(dash-chat/dash-chat#718) and were checked against the code after the
pre-accept stack landed. They are not about pre-accept, but they break the
same properties.

### 13. TODO: an operation the push extension recorded is forgotten while its secret is missing

`Node::import_extension_processed_operations` imports a recorded operation
only when its body reads. `OpStore::get_operation` gives `None` for
`Unreadable::SecretMissing` as it does for an operation that can never be
read, and the record is then deleted with
`forget_extension_processed_operation`. The import runs right after the
spaces are initialised, when a secret may simply not have arrived yet, so the
operation is never handed to the app layer. Not resumable: keep the record
when the secret is missing and only forget what is permanently unreadable.

### 14. TODO: a device-group operation is judged by today's membership

`OpProjection::reduce` rejects a `Payload::DeviceGroup` operation as invalid
unless its author is in `Node::space_members` of the device group right now.
`space_members` is also empty while p2panda does not hold the group yet. An
`AddContact`, `BlockAgent` or `SetProfile` from one of my devices that is
reduced before the group is materialised, or after that device was removed,
is acknowledged as invalid and lost. Not rebuildable: the result depends on
when the operation is reduced, not on its place in the log. Tell "no group
yet" (retry) from "not a member" (invalid), and check membership as of the
operation.

### 15. TODO: `IntroduceAgents` marks a group chat without checking who says so

The `ChatPayload::IntroduceAgents` arm calls `mark_group_as_group_chat` and
`save_agent_mapping` for any author on any topic, so a direct chat peer can
have our direct chat projected as a group. This is the missing half of item
9: whichever of the two claims is reduced first wins. The arm also runs on
every member addition (`add_group_member` introduces agents too), so
`GroupChatAdded` is emitted again each time, against the comment above it.

### 16. TODO: a dropped frontend notification is never made up for

`notify` in `app_processing.rs` uses `try_send` and logs when the channel is
full. The frontend stores fetch a log once and then only append from the
notifications (see item 12), so a dropped one leaves the UI stale until
restart. The frontend's state is derived state with no way to rebuild: on a
drop, remember it and emit one "refetch" event when the channel drains.

### 17. TODO: a failed space join is remembered until restart

`Space::pending` in `node/streams.rs` keeps `joined` as a `Shared` future
that turns an error into `None`. After one failed `PendingSpace::joined()`
every later `Space::run` on that topic returns `SpaceNotJoined`: publishing,
membership changes and blob encryption all fail until the process restarts,
and nothing tries the join again. A timeout does not have this effect, only
the error. Not resumable: do not cache the failure, or drop the publisher so
the next call opens the space again.
