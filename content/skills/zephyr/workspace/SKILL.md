---
name: zephyr/workspace
description: Read a west workspace - the manifest, imports, project revisions, modules and the application root. Use it to inventory a Zephyr project and its pinned dependencies.
translations:
  sv:
    description: "Läs en west-arbetsyta: manifestet, importerna, projektens revisioner, modulerna och applikationens rot. Använd det för att inventera ett Zephyr-projekt och dess låsta beroenden."
version: 1.0.0
license: Apache-2.0
author: Swedish Embedded AB
sven:
  needs:
    effects: [read_file]
---

# Zephyr: workspace

1. Read `west.yml` (or the manifest the project names). Record each project:
   name, remote, revision, path, and what it imports.
2. A revision that is a SHA is pinned. A branch is not pinned. Say so.
3. Compare the checked-out revisions with the manifest when the checkout is
   present (`west list` output, or the `.git` of each project).
4. Find the application root: the directory with the application's
   `CMakeLists.txt` and `prj.conf`.
5. List what is not resolved: imports without a checkout, modules without a
   revision.

Do not fetch a remote. Do not run `west update` unless the person asks.
