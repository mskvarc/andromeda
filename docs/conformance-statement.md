# Conformance statement

Every release attaches Andromeda's NGSI-LD Implementation Conformance Statement (ICS) as `andromeda-ics-vX.Y.Z.pdf`. It is the ICS pro forma of ETSI TS 104 187 V1.1.1 (2026-10), Annex A, completed for the release, and says for each of its 159 items, 95 features and 64 API operations, whether Andromeda supports it and which tests of the suite show it. Clause A.0 of TS 104 187 allows the pro forma to be reproduced and the completed statement to be published. Clause 4 requires a reproduction to keep the numbering and order of the items, so item numbers, their order and their mnemonics stay as published, even where several items share a mnemonic.

## Files

`docs/conformance-statement/` holds the sources, which Typst renders to PDF.

- `ics.typ` is the template. It reproduces Annex A, adds the statement's front matter, an Evidence and notes section and a Corrections and remarks section. Everything in it is there for a reader. A.0, A.1, A.2.1 and A.2.6 address the supplier, and the mnemonic tables of A.6 and A.7 only map mnemonics that each table of A.5 already gives, so they are left out. Clause 4 asks for a pro forma technically equivalent to Annex A that keeps the numbering and order of its items, completed as A.1 instructs, and not for those texts.
- `pro-forma.toml` is the published pro forma, its 42 tables with every item's number, order and mnemonic, and the corrections and remarks. It changes only when ETSI revises the pro forma.
- `statement.toml` holds the answers, the specification they are given against, the A.2 identification and the A.4 answer.

The two monochrome lockups of the logo are in `docs/assets/`, and the README uses the same two files. The fonts aren't kept in the repository. A build fetches Inter, Sora and Iosevka at pinned versions, as [Building](#building) describes.

## Answering an item

Answers are given against ETSI GS CIM 009 V1.9.1, Andromeda's target. The pro forma cites V1.6.1, but its Clauses column follows the numbering of V1.9.1. Clause A.1.3 of TS 104 187 asks for an explicit answer in every support box, so every item is answered `Y` or `N`, and the gate `conformance_statement` refuses an item without one.

1. Read the clauses the item cites in GS CIM 009 V1.9.1. For an API operation of A.5.2 that is the operation's clause 5.x.y and its HTTP binding clause 6.x.3.y.
2. Collect the suite tests whose `/// Clause:` line names one of those clauses or a sub-clause of one, and the ports of the ETSI cases tagged with it.
3. Cite the one to three tests that exercise exactly this item, the most direct ones, each by its test id, as [Testing](contributing/testing.md#writing-suite-tests) defines it. `n_ent_cre_0001` cites `n_ent_cre_0001_a_minimal_entity_is_created_and_reads_back`. A whole module is never cited.

Each answer names its item in a comment after its header, the item's Feature followed by its Subfeature where it has one, as in `[answers."A.5.2.22/2"] # /temporal/entities/{entityId} DELETE`, so the file reads without the pro forma beside it.

An item answered `Y` cites tests that show the broker does what the item names. An item answered `N` cites a test that pins how the broker refuses, and its `notes` say why. Where GS CIM 009 V1.9.1 contradicts itself on a point an answer rests on, such as `expiredBy` in clause 4.5.25 against `expiresAt` in clause 5.2.39, the item's note says so and what the broker does. An item that no test pins gets the test first, in the same pull request.

## What counts as evidence

A cited test counts only if it passed on the commit the statement is built from. `ci-ok` requires the `ngsi_ld`, `etsi`, `annex_c` and `upgrade` trees, and the statement cites tests of `distributed` and `andromeda` as well, so the `suite` workflow runs those two green on a release commit before it is tagged, as [Release process](release-process.md#stable-release) describes. A test that is red there is not evidence, so the release waits for the fix, or the item is answered `N` with a test that pins what the broker does and a note that names the difference.

A cited id names exactly one test of the suite that isn't ignored. The gate `conformance_statement` fails on an id that no test holds or that only an ignored test holds, and `shared_test_id` keeps ids unique. A test renamed in its descriptive part keeps its citations, and a test renumbered or deleted is replaced in every answer that cites it, in the same pull request.

The statement changes with the code, in the pull request that changes a behaviour or a cited test, and with the pro forma when ETSI revises it. Nothing in it changes for a release, since the version and the date come from the tag.

## Corrections and remarks

A Clauses value of the published pro forma that is wrong is corrected, and the published text is kept. The item names its correction in `marks` and keeps the published value in `published_clauses`, and the statement prints the change as a tracked change, the published text struck through and the correction underlined. A correction that records how the statement handles a defect elsewhere carries a `handling`, beside the `published` text or an `observation`. Each correction gives its `reason`. A gap that only ETSI can close, such as an item whose description doesn't match the clause it cites, is a remark, with an `observation` and a `handling`, and is not filled in.

## Checks

The template checks only its `version` and prints the sources as they are, so the gate `conformance_statement` holds them to the pro forma and the suite. It runs with the other [architecture gates](contributing/architecture.md#what-the-gates-catch) on every pull request, and a release refuses a tag whose commit has no passing `ci-ok` check, so no released statement fails it. It fails on an item out of published order, a table whose group the pro forma doesn't list, an answer for an item the pro forma doesn't have, an item without an answer, an answer whose header doesn't name its item as the pro forma does, a support value other than `Y` or `N`, an item with no evidence or more than three tests, an evidence entry that isn't a test id, a test cited twice in one item, an `N` without a note, an A.4 answer other than `Yes` or `No`, an empty identification field, a Subfeature that isn't an HTTP method, a mark that names no correction or remark, a `published_clauses` missing from an item a correction marks or present on any other item, a correction or remark of no known shape, and a text the template prints that is missing or a key it doesn't read. Each refusal names the item, table, correction or remark it concerns, and a citation of a test the suite doesn't run names the item and the id.

## Building

The `statement` job of the `release` workflow builds the statement after `checks`, beside `seal`, and no image is pushed until it passes. It fetches Typst 0.15.1, Inter 4.1, Sora 2.000 and Iosevka 34.9.2, checks each download against the SHA-256 the workflow names, and caches none of them, since a tag run restores only the caches of its own tag and of `main`. The release attaches the PDF with its build provenance attested, as [Release assets](release-process.md#release-assets) describes.

To build it locally, install Typst 0.15.1 and put the five font files the statement sets into one folder beside the checkout, here `../statement-fonts`. Each download can be checked against the SHA-256 the `statement` job names.

- `InterVariable.ttf` comes from `Inter-4.1.zip` of the [Inter 4.1 release](https://github.com/rsms/inter/releases/tag/v4.1).
- `Sora[wght].ttf` comes from `fonts/variable` of the [Sora repository at commit `345772c`](https://github.com/sora-xor/sora-font/tree/345772cfcc247cdb5c54f2f3b51d908799fc5538/fonts/variable), since Sora publishes no releases.
- `Iosevka-Regular.ttf`, `Iosevka-Medium.ttf` and `Iosevka-SemiBold.ttf` come from `PkgTTF-Unhinted-Iosevka-34.9.2.zip` of the [Iosevka 34.9.2 release](https://github.com/be5invis/Iosevka/releases/tag/v34.9.2).

Then run this from the root of the repository.

```
version="$(git rev-parse --short HEAD)"
SOURCE_DATE_EPOCH="$(git log -1 --format=%ct)" typst compile --root docs --ignore-system-fonts --ignore-embedded-fonts --font-path ../statement-fonts --pdf-standard ua-1,a-2a --input "version=${version}" docs/conformance-statement/ics.typ "../andromeda-ics-${version}.pdf"
```

- `version` is the release tag for a release and the short hash of the commit for any other build. The build refuses anything else.
- The statement is dated by `SOURCE_DATE_EPOCH`, read in UTC, which is also the PDF's creation date. Without it the statement carries today's date.
- `--root docs` lets the template read the logo lockups in `docs/assets/`, outside its own folder.
- `--ignore-system-fonts` and `--ignore-embedded-fonts` set the statement in those five files alone, so two builds of one commit give the same file.
- `--pdf-standard ua-1,a-2a` makes Typst check the PDF against PDF/UA-1 and PDF/A-2a.

A release's statement is dated by its tag's creation time, so a build from the tag gives the attached file byte for byte.

```
git checkout vX.Y.Z
SOURCE_DATE_EPOCH="$(git for-each-ref --format='%(creatordate:unix)' refs/tags/vX.Y.Z)" typst compile --root docs --ignore-system-fonts --ignore-embedded-fonts --font-path ../statement-fonts --pdf-standard ua-1,a-2a --input version=vX.Y.Z docs/conformance-statement/ics.typ ../andromeda-ics-vX.Y.Z.pdf
```
