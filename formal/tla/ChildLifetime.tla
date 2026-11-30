--------------------------- MODULE ChildLifetime ---------------------------
\* SPDX-License-Identifier: Apache-2.0
\* Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
\*
\* Nothing an agent starts outlives the session that started it.
\*
\* Models `crates/tools-exec/src/lineage.rs` on one tree: a root run (its
\* keeper RK and agent RA), a sub-agent the root's `task` tool started (its
\* keeper CK and agent CA), a command CA runs (X), and a command that
\* detaches (Y, started through a shell S that exits: Y is orphaned). Any
\* process but the root's keeper may be killed outright at any moment (the
\* root's keeper killed outright is the documented limit). A process whose
\* parent ends is taken by its nearest live ancestor that is a subreaper, or
\* by init. The design the code took:
\*   - every agent runs under a keeper, a subreaper that ends its tree when
\*     its agent ends, or when the session it is bound to ends;
\*   - an agent ends its own descendants when its keeper is gone.
\* Two rejected designs are run to fail:
\*   SignalOnly   no keepers: the sub-agent dies with its parent
\*                (PR_SET_PDEATHSIG), as before, and its commands do not
\*                (`ChildLifetimeSignalOnly.cfg`, NothingOutlivesTheRoot);
\*   NoSubreaper  keepers that are not subreapers: an orphaned command goes
\*                to init (`ChildLifetimeNoSubreaper.cfg`, NothingOutlivesTheRoot).

EXTENDS Naturals, FiniteSets

CONSTANTS SignalOnly, NoSubreaper

Procs == {"RK", "RA", "CK", "CA", "S", "X", "Y"}
Commands == {"S", "X", "Y"}
Keepers == IF SignalOnly THEN {} ELSE {"RK", "CK"}
\* Who a keeper keeps, and what it is bound to.
AgentOf == [k \in {"RK", "CK"} |-> IF k = "RK" THEN "RA" ELSE "CA"]
BoundTo == [k \in {"RK", "CK"} |-> IF k = "RK" THEN "none" ELSE "RA"]
Subreapers == IF NoSubreaper THEN {} ELSE Keepers

Init0 ==
    IF SignalOnly
      THEN [p \in Procs |-> CASE p = "RK" -> "init" [] p = "RA" -> "init"
                                [] p = "CK" -> "init" [] p = "CA" -> "RA"
                                [] p = "S" -> "CA" [] p = "X" -> "CA" [] p = "Y" -> "S"]
      ELSE [p \in Procs |-> CASE p = "RK" -> "init" [] p = "RA" -> "RK"
                                [] p = "CK" -> "RA" [] p = "CA" -> "CK"
                                [] p = "S" -> "CA" [] p = "X" -> "CA" [] p = "Y" -> "S"]

VARIABLES alive, parent

vars == <<alive, parent>>

\* In the SignalOnly design the keepers do not exist.
Init ==
    /\ alive = [p \in Procs |-> ~(SignalOnly /\ p \in {"RK", "CK"})]
    /\ parent = Init0

RECURSIVE Below(_, _)
\* Live processes below `p` following parent links (depth bounded by the tree).
Below(p, n) ==
    IF n = 0 THEN {}
    ELSE LET kids == {q \in Procs : alive[q] /\ parent[q] = p}
         IN kids \union UNION {Below(q, n - 1) : q \in kids}

Tree(p) == Below(p, 7)

RECURSIVE Adopter(_, _, _)
\* Where an orphan of `p` goes when `dead` end: the nearest subreaper above
\* it that lives on, else init.
Adopter(p, dead, n) ==
    IF n = 0 \/ parent[p] = "init" THEN "init"
    ELSE IF parent[p] \in Subreapers /\ alive[parent[p]] /\ parent[p] \notin dead THEN parent[p]
    ELSE Adopter(parent[p], dead, n - 1)

\* `dead` end at once; their live children are adopted.
End(dead) ==
    /\ alive' = [p \in Procs |-> alive[p] /\ p \notin dead]
    /\ parent' = [p \in Procs |->
                    IF parent[p] \in dead /\ p \notin dead
                      THEN Adopter(p, dead, 7)
                      ELSE parent[p]]

\* Killed outright (SIGKILL): an agent, a keeper below the root, a command.
Kill(p) ==
    /\ alive[p]
    /\ p # "RK"
    /\ End({p})

\* The shell that started Y exits: Y is orphaned.
ShellExits == alive["S"] /\ End({"S"})

\* A keeper whose agent ended, or whose bound session ended, ends its tree.
KeeperReacts(k) ==
    /\ k \in Keepers
    /\ alive[k]
    /\ \/ ~alive[AgentOf[k]]
       \/ BoundTo[k] # "none" /\ ~alive[BoundTo[k]]
    /\ End(Tree(k) \union {k})

\* An agent whose keeper is gone ends its own descendants and itself.
AgentReacts(a) ==
    /\ ~SignalOnly
    /\ a \in {"RA", "CA"}
    /\ alive[a]
    /\ ~alive[IF a = "RA" THEN "RK" ELSE "CK"]
    /\ End(Tree(a) \union {a})

\* SignalOnly: the sub-agent dies when its parent does (PR_SET_PDEATHSIG).
DeathSignal ==
    /\ SignalOnly
    /\ alive["CA"]
    /\ ~alive["RA"]
    /\ End({"CA"})

Next ==
    \/ \E p \in Procs : Kill(p)
    \/ ShellExits
    \/ \E k \in {"RK", "CK"} : KeeperReacts(k)
    \/ \E a \in {"RA", "CA"} : AgentReacts(a)
    \/ DeathSignal

Spec ==
    /\ Init /\ [][Next]_vars
    /\ \A k \in {"RK", "CK"} : WF_vars(KeeperReacts(k))
    /\ \A a \in {"RA", "CA"} : WF_vars(AgentReacts(a))
    /\ WF_vars(DeathSignal)

TypeOK ==
    /\ alive \in [Procs -> BOOLEAN]
    /\ parent \in [Procs -> Procs \union {"init"}]

\* Once the root's agent has ended, everything below it ends.
NothingOutlivesTheRoot == []( ~alive["RA"] => <>(\A p \in Procs \ {"RK"} : ~alive[p]) )
=============================================================================
