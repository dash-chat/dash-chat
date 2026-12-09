# ACID and replay: known gaps

Status: findings from a review of the pre-accept work (contact requests,
preaccept logs, acceptance, replay into the settled space). Three are fixed;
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

### 2. Delete-for-me was undone by replay

Tombstones are keyed by operation hash. A message deleted while it only sat in
a preaccept log came back when its author republished it into the space: the
copy has the same reference and a new hash.

Now tombstones are stored by operation reference (`reference_tombstones`), so
one covers every copy of the operation, whenever each is processed. A
delete-for-me also covers a message this device has not received yet.

### 3. Own preaccept operations depended on reduce order

Only our own contact request registered the chat a preaccept operation names.
Reduced before the request (a rebuild, or the push extension's import), our
own preaccept operations were rejected as invalid, for good.

Now `claim_preaccept_chat` registers the chat for our own operations as it
does for the peer's.

## Open

### 4. A peer's preaccept operation can take the row of our request

`contact_requests` is keyed by `(peer, chat)`. A preaccept operation from
the peer that names *our* placeholder id, reduced before our own request, inserts the
row with the peer as requester. Our request's insert is then ignored, and
`record_contact_request` finds no row for us: our request has no
`requested_at`, so it cannot cross and an acceptance cannot settle.

### 5. More than one request per `(peer, requester)` is ambiguous

`record_contact_request` dates every row of a requester, and `contact_request`
reads one with no order. A peer that sends two requests naming different
placeholder ids, or a preaccept operation naming another id than its request,
leaves several dated rows. The space does not depend on which one is read,
since the acceptance names it.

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

`register_direct_chat_space` refuses an id known as a group chat, but
`mark_group_as_group_chat` does not refuse one known as a direct chat. A peer
who names a group's id as "our direct chat" before we reduce the group's
`IntroduceAgents` wins; with a pending request to them, our group messages
could be sealed into their inbox. A rebuild in the other order gives a
different projection.

### 10. The requested-inbox row is written after the contact is established

In `add_contact`, publishing our request awaits its processing. When that
request completes a crossing, the contact is established (and requested inbox
rows removed) before `add_contact` adds its own row, which then survives
until it expires. `PendingContactRequest` is published after the contact
exists, too.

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
