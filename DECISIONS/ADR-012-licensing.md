# ADR-012: Licensing

Status: **open, needs the project owner's decision.**

Until decided, the repository has no LICENSE file (all rights reserved by default), and
no third-party engine code or card scripts are included.

Facts that bear on the choice:
- Card data comes from Scryfall bulk files, which we may cache and use under Scryfall's API
  terms (attribution, no paywalling the data itself, rate limits). We do not redistribute images.
  Card names and text are Wizards of the Coast IP, used under the Fan Content Policy.
- The committed fixture `fixtures/cards-mini.json.gz` (~990 cards) is derived from Scryfall data.
- **GPL-3.0** would let us import or translate Forge's card scripts (~30k cards), which is the
  largest available shortcut for card coverage (risk R1). The whole project would then be GPL-3.0.
- **MIT / Apache-2.0** keeps the project permissive. XMage (MIT) code can be consulted and
  ported with attribution, but its cards are Java classes, so porting is slow. Forge scripts
  could not be used.
- Running Forge/XMage as separate processes for differential testing is fine under either choice.

Revisit: when the owner decides; record the choice and add LICENSE + NOTICE files.
