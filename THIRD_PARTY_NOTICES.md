<!-- SPDX-License-Identifier: Apache-2.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# Third-party notices

This file ships with every release of sven (as a release asset beside the programs, and in `/usr/share/doc/sven/` of the
`.deb`), with `THIRD_PARTY_LICENSES.txt`, which holds the licence texts named below. The full list of what sven is built
from is `Cargo.lock`; the release's list of components and its checks are made by the repository's release process.

## nvim-rs 0.9.2: GNU LGPL 3.0

What it is: a library that talks to Neovim (crate `nvim-rs`, used by `sven-tui-nvim`). It is linked **statically** into
the `sven` program.

What the licence asks, and where it is met:

| Duty (LGPL-3.0, section 4) | Where it is met |
|---|---|
| Say that the library is used and that it is covered by the licence, and give the texts of the LGPL and of the GPL | This file, and `THIRD_PARTY_LICENSES.txt` beside it |
| Let the user modify the combined work for their own use and reverse engineer it to debug those changes | sven's licence (Apache-2.0, `LICENSE`) puts no limit on either |
| Give the user what they need to relink the program with a changed library: the source of sven and the exact versions of every library | The source of every release is public at https://github.com/swedishembedded/sven under the tag of the release; `Cargo.lock` names the exact version and checksum of `nvim-rs`. How to relink is below |
| Offer the source of the library | It is the crate `nvim-rs` 0.9.2 on crates.io, unchanged (https://crates.io/crates/nvim-rs/0.9.2), and https://github.com/KillTheMule/nvim-rs. Swedish Embedded AB also sends it on request: info@swedishembedded.com |

To relink with a changed library, take the source of the release, put the changed library in a directory beside it and
add to `Cargo.toml`:

```toml
[patch.crates-io]
nvim-rs = { path = "../nvim-rs" }
```

then run `cargo build --release`. The program that results is the program of the release with your library in it.

## option-ext 0.2.0: Mozilla Public License 2.0

What it is: a small library for options (crate `option-ext`, used through `dirs-sys`). It is linked statically, and sven
uses its files **unchanged**.

The licence asks that the recipient is told that the covered files are under the MPL, is told how to get their source,
and is given a copy of the licence (section 3.2). The source is the crate `option-ext` 0.2.0 on crates.io, which
`Cargo.lock` pins by checksum (https://crates.io/crates/option-ext/0.2.0). The text of the licence is in
`THIRD_PARTY_LICENSES.txt`. The licence covers the files of the library only: sven's own files are not under it.

## terminfo 0.9.0: WTFPL 2

What it is: a library that reads terminal descriptions (crate `terminfo`). The licence says "You just DO WHAT THE FUCK
YOU WANT TO" and has no other condition, so use in a product that is sold is allowed and nothing has to accompany the
program. Its text is in `THIRD_PARTY_LICENSES.txt` for the reader.

Swedish Embedded AB implements solutions for software that ships with the notices that its parts ask for, for its clients.
If your team needs expertise in open-source licence compliance then you can procure our services by sending an email to
info@swedishembedded.com.
