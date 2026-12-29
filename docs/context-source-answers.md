# Answers of context sources

A context source is an endpoint somebody registered, and it decides what it answers with. The broker reads an answer into memory before anything is made of it, so without a limit one source could take all the memory the broker has. An answer is therefore held to what a client's request is held to, and all the answers held at once share one budget.

## One answer

`federation.forwarding.max_answer_body`, 64 MiB by default, is the most the broker reads of one answer. An answer is read piece by piece. One that announces a larger `Content-Length` is refused before any of it is read, and any other at the piece that takes it past the limit. The rest is never read, and the connection is closed. An answer that carries no data is read to 1 MiB at most. That is the answer to `GET /info/sourceIdentity`, which describes a broker, and the answer to a forwarded Subscription, which may be waited for much longer than any request runs.

The cost of an answer follows its JSON values more than its bytes, since a value of two bytes becomes a node of the model. So an answer also holds at most `request_limits.max_json_values` values, 4 000 000 by default. They are counted before anything is built, and geometry positions and JSON literals count too. The broker asks a source for up to 1000 entities at a time, so a page of entities with very detailed geometries can pass the limit where each of them is well within its own. Raise `request_limits.max_json_values` at the broker that forwards to such a source.

An Andromeda broker never answers with more than its own `request_limits.max_page_body`, which is 64 MiB by default too. Where that was raised at a source, raise `federation.forwarding.max_answer_body` at the broker that forwards to it.

## One entity

An entity of an answer, or of a notification a source sends for a forwarded subscription, holds at most `request_limits.max_entity_json_values` values, 1 000 000 by default. As for a write, geometry positions and JSON literals don't count. What an answer or a notification carries beside a write does count, because it is expanded with the rest. That is the previous values of `showChanges`. A Linked Entity nested by `join=inline` is an entity of its own, held to the limit apart from the one it is nested in. Only where the `@context` of an answer needs the full JSON-LD processor are the two expanded, and counted, together.

A Temporal Evolution grows with every instance recorded, and each instance was written on its own. So the limit holds for each instance of a history, and not for the history. Aggregated values are held only to the limit on the whole answer.

## Every answer at once

`federation.forwarding.max_answers_in_flight`, 256 MiB by default, bounds the answers held at once over every request of every tenant. The setting is experimental, so it may change or go away in any release. A query reads each source page by page and keeps every page until the last source has answered, because the entities are merged before the result is paginated (clause 5.7.2.4). A history is resumed window by window, and Linked Entities are fetched level by level. So a limit on one answer alone would not bound one request. An answer counts from its first byte until the request that read it is answered. The evaluation of a change for the Subscriptions it concerns, and each pass of a Snapshot's capture, count as a request does.

An answer takes room for its bytes, or 16 bytes for each of its values where that is more, and never more than `federation.forwarding.max_answer_body`. A value takes about as much in the text of ordinary entities, so only answers of many short values, such as coordinates or long lists of numbers, take noticeably more than their size. Where several registrations read one answer, or a request reads one from the cache, each reader copies what it reads and takes room of its own.

An answer that finds no room is refused at once, and nothing is queued. A query that waited while it holds pages would hold budget that other waiting queries need. The last eighth of the budget is kept for answers of at most 64 KiB, as far as `federation.forwarding.max_answer_body` leaves room for it, so a few large pages leave room for retrievals and for the short answers to writes.

A request whose answers don't fit the budget together goes without those that found no room. That can happen to a temporal query or to the capture of a Snapshot that reads long histories of thousands of entities. The capture doesn't fail for it, and its execution result names the source that is missing. Raise the budget where such requests are expected.

An answer costs several times its size while its entities are decoded and written to the client, and one of many short numbers far more. An answer of 8 MB with all the values allowed by default takes several hundred MiB. So the budget should be a small fraction of the memory the broker may use. In a container with less than 2 GiB, lower it together with `request_limits.max_json_values`.

## What becomes of a refused answer

- **A read** goes on without the source and is answered from the others. Its `NGSILD-Warning` names the registration and the setting (clause 6.3.17). The code is 111 for an answer past a limit, whose payload can't be used, and 199 where the budget had no room, which is no fault of the source. Where no other source holds the data, the request ends as it does after any other failure of its only source.
- **An entity past its limit** is left out alone. It is counted in the 111 warning about the entities of an answer that can't be used, and logged with its reason. In a notification it is left out and logged, and the subscriber is notified of the others.
- **A write** stands on the status of the answer, which is the source's verdict whatever its body holds. A `207` is the exception. It says that part of the operation failed and leaves it to the body which part, so without its body the write counts as one that may have been carried out in part.

No refused answer starts the cooldown of the registration. The source did answer, and the size of an answer follows from what it was asked for.

## The answer cache

A registration with a `cacheDuration` has its answers cached for as long as it says, which is far longer than an exchange. Cached answers are not counted against the budget, because they would take it from the answers being read. The cache of each tenant is bounded on its own, by `federation.response_cache.max_entries` and by `federation.response_cache.max_size`, 256 MiB by default, an experimental setting that may change or go away in any release. A full cache admits nothing until an answer it holds expires.
