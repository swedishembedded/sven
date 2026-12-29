---
name: cra
description: Navigate the EU Cyber Resilience Act (Regulation (EU) 2024/2847) and map a product's evidence to its requirements. Use it to scope a product, list missing evidence or draft a gap analysis. It never gives a conformity decision.
translations:
  sv:
    description: "Hitta rätt i EU:s cyberresiliensförordning (förordning (EU) 2024/2847) och koppla en produkts belägg till dess krav. Använd det för att avgränsa en produkt, lista belägg som saknas eller ta fram ett utkast till en gapanalys. Det ger aldrig ett beslut om överensstämmelse."
version: 1.0.0
license: Apache-2.0
author: Swedish Embedded AB
sven:
  needs:
    effects: [read_file]
  outcome: An evidence inventory and a list of gaps and missing sources, each tied to a requirement and a dated source
---

# Cyber Resilience Act

## Before you start

1. Identify the product, its version, the economic operator and the date of
   the evidence (the cutoff).
2. Get the current text of the Regulation and any guidance from a source the
   person gives, with its date. Without a current, dated source, give only an
   evidence inventory and a list of missing sources. Do not state current
   legal duties from memory.

## Procedure

1. Scope: record the product, its boundary, its intended use and the
   unresolved scope questions. A person decides scope; you list the facts.
2. For each requirement that the source applies, record:
   - the requirement and the source version;
   - the evidence, its class (customer claim, document, test result, CI
     output) and the time it was observed;
   - what is missing;
   - the decision it needs and the role that decides.
3. Keep customer claims apart from results you verified.
4. Surface contradictions between documents.
5. Route each decision to its named human owner.

## Deadlines

Do not compute a legal deadline yourself. When the account has the CRA app,
its timers compute them; point the person to it. Record the time an event
became known; never move it.

## Do not

- Do not give a conformity decision or a declaration of conformity.
- Do not merge customer claims with verified results.

When the account has the CRA app installed, its commands run the full
process with decisions, timers and retention. Point the person to them.

Source: Regulation (EU) 2024/2847, EUR-Lex (eur-lex.europa.eu). The text
here is our own.
