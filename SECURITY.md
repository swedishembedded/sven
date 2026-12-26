<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
-->

# Security policy

This policy covers sven. If you think you found a security problem, please tell us before you tell anyone else.

## How to report

Send an e-mail to **info@swedishembedded.com** with the subject "Security: sven".
Please include:

- what you found and what it lets an attacker do;
- the version or commit, and how you installed or built it;
- the steps to repeat it, and a small example if you can;
- how you want to be named, if at all.

Do not put a vulnerability in a public issue or a pull request. Do not send secrets or other people's data. If you
have a key or a file that you should not have, tell us and delete it.

## What to expect

We are a small company. We answer in this order, and we say so if we cannot keep a time:

- We confirm that we received your report within 5 working days.
- We tell you what we think of it, and what we plan, within 15 working days.
- We fix a confirmed problem in a new release and say in the release notes that it is a security fix. A problem that is being
  used against people comes first.
- We tell you when the fix is out, and we credit you if you want, after the fix.

We ask you to keep the report private until the fix is out, or for 90 days, whichever comes first. If we need more time we
will ask. We do not run a bug bounty.

## Supported versions

Only the **latest release** gets security fixes. If you find a problem in an older version, check that the latest
release still has it. Releases are listed in `CHANGELOG.md`.

## Scope

Sven is an agent that reads files, runs commands and calls tools for the person who runs it. Report a way to make it act outside the permissions and limits that its user set, to leak a secret or a file that it should not read, to run a command that it should have refused, or to be steered by content that it reads (a file, a web page, a tool answer) into doing so.

In scope:

- The `sven` command-line tool and its terminal interface.
- The permission model, the shell and file tools, the sandbox and the limits on what an agent can reach.
- Loading of tool packages, skills and servers (including the Model Context Protocol), and what they can reach.
- The agent framework and SDK in this repository, and the release files.

Out of scope:

- What a language model chooses to say or write, when sven acted inside the permissions its user set.
- A weakness that needs the user to approve a dangerous action that sven showed clearly, or to turn off a protection on purpose.
- Denial of service by sending a very large volume of valid requests.

If a weakness is in a library that we use, report it to its maintainers, and tell us as well so that we can update.

Test only against your own installation and your own data. Do not access data of others, do not degrade a service that other
people use, and do not use social engineering.
