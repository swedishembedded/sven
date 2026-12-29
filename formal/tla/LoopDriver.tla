------------------------------ MODULE LoopDriver ------------------------------
\* SPDX-License-Identifier: Apache-2.0
\* Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
\*
\* A loop that drives one thread of a conversation: the loop's machine, the
\* turns of the conversation's agent, the person's messages and commands, a
\* session goal, and a host that can restart, all interleaved.
\*
\* This models the protocol of ADR 0012 around `Goal.tla`'s policy: the loop
\* prompts that start a turn, the verdict of a message step (a call of the
\* model, or the fallback verdict turn, asked again at most two times), the
\* exit status of a command step, the Blocked rest, a step run again, and the
\* authority of a turn that a loop prompt started (origin `Loop`). The goal
\* policy that decides a step's verdict is abstracted to its parameter
\* (`BlockedAfter`) and its bounds; `formal/lean/Sven/Goal.lean` proves the
\* policy itself for every value of that parameter from 1.
\*
\* The loop has four steps in one thread: a message step (1), a command step
\* (2) and a for-each of two message items (3 and 4). The model is small on
\* purpose: it holds every kind of step and the order rule, and nothing more.
\* A repair turn after a failed command is abstracted to its count: the
\* command is run again (`RepairMax` = 1) and then the step is Blocked.
\*
\* The claims, for every interleaving the bounds allow:
\*
\*   OneDriverInFlight -- at most one driver has a turn in flight.
\*   NoPromptWhenNotDue -- a loop prompt is sent only while the loop is
\*       Running and no message of the person waits.
\*   CommandStepNeedsExit -- a command step is Completed only after exit 0
\*       or a person's "mark done".
\*   CompletedStepsStay -- a step that Completed does not run again without
\*       a rerun (or a person's "try again" of a Blocked step).
\*   ItemsInOrder -- a step does not start before the steps before it
\*       Completed or were Skipped (items included).
\*   LoopTurnsHaveNoAuthority -- a turn of origin `Loop` never starts,
\*       resumes, cancels or unblocks a loop, and never changes a protected
\*       step.
\*   OneEffectPerRequest -- each accepted request id has one effect, also
\*       across a restart.
\*   BlockedAtOnce -- the first `blocked` verdict makes the step Blocked, in
\*       the same state, and a Blocked step leaves the loop Blocked (no
\*       prompt follows: see NoPromptWhenNotDue). A person's "Stop here" of
\*       the running message step (UNB-3) does the same: the step is Blocked,
\*       "stopped by you", and the loop rests there. It is not a pause. A
\*       stop that finds no turn of a message step in flight changes
\*       nothing, and the model's own call of it is refused by origin.
\*   MessageStepNeedsAVerdict -- a message step without checks is Completed
\*       only after a valid `done` verdict or a person's "mark done"; an
\*       answer that is not valid changes no state of the step.
\*   LoopSettles -- (liveness) with no pause or cancel of a person, a
\*       Running loop reaches Completed or Blocked.
\*
\* Each claim has a switch, run as shipped (must pass) and as the rejected
\* alternative (must fail, on that claim), as in `Goal.tla`:
\*
\*   ExclusiveTurns -- TRUE: a loop prompt starts only with no turn in
\*       flight. FALSE: it can start in a person's turn.
\*   PersonFirst -- TRUE: no loop prompt while a message of the person waits.
\*   ReportChecked -- TRUE: the model's `done` completes only the running
\*       message step of a loop turn. FALSE: any turn can complete any step.
\*   RestartKeepsProgress -- TRUE: a restart keeps the completed steps.
\*       FALSE: it rewinds them to the start.
\*   OrderChecked -- TRUE: the machine takes the first step that did not
\*       settle. FALSE: any step that did not start.
\*   OriginChecked -- TRUE: the machine refuses, by the turn's origin, the
\*       calls a person alone may make. FALSE: it takes them from any turn.
\*   DedupDurable -- TRUE: the ids of answered requests survive a restart
\*       (they are in the journal). FALSE: they are kept in memory only.
\*   BlockedAfter -- the policy parameter. 1 for a step of a loop in a
\*       conversation (one `blocked` blocks); 3 is the session goal's.
\*   ValidatedVerdict -- TRUE: an answer that is not valid has no effect.
\*       FALSE: it counts as `done`.
\*   BoundedAsks -- TRUE: three answers with no valid verdict, or the end of
\*       the step's turn budget, block the step. FALSE: the machine asks for
\*       ever.
\*   StopBlocks -- TRUE: a person's "Stop here" blocks the step. FALSE: it
\*       pauses the loop, the step as it was.
\*   PersonStops -- TRUE: the person (and the model) can pause, cancel or
\*       stop a step. FALSE only for the liveness claim.
\*
\* Swedish Embedded AB implements solutions for agents that follow a plan
\* with a check at each step while a person watches and steers, for its
\* clients. If your team needs expertise in agent workflow protocols then you
\* can procure our services by sending an email to info@swedishembedded.com.

EXTENDS Naturals, FiniteSets

CONSTANTS ExclusiveTurns, PersonFirst, ReportChecked, RestartKeepsProgress,
          OrderChecked, OriginChecked, DedupDurable, ValidatedVerdict,
          BoundedAsks, PersonStops, StopBlocks,
          BlockedAfter,  \* the policy parameter, at least 1
          MaxReq,        \* request ids of the person's commands
          MaxMsgs,       \* messages of the person over a behaviour
          MaxRestarts,   \* restarts of the host over a behaviour
          MaxTurns       \* loop turns of a step (its turn budget)

Steps == 1..4
Kind == [i \in Steps |-> IF i = 2 THEN "cmd" ELSE "msg"]
Settled == {"Completed", "Skipped"}
Reqs == 1..MaxReq
Kinds == {"start", "pause", "resume", "cancel", "tryAgain", "markDone", "skip",
          "rerun", "stopStep"}
RepairMax == 1
AskMax == 3     \* a verdict turn and two asks again

VARIABLES
    loop,         \* "Ready" | "Running" | "Paused" | "Blocked" | "Completed" | "Cancelled"
    st,           \* the state of each step
    how,          \* what completed each step
    ph,           \* the step's phase: "work" | "verdict"
    fails,        \* verdict turns that ended with no valid verdict
    turns,        \* loop turns of the step, up to its budget
    bcount,       \* `blocked` verdicts in sequence
    repairs,      \* command repairs used
    reported,     \* a valid `report` call was made in the turn in flight
    flight,       \* the turns in flight, by origin
    personWaits,  \* a message of the person waits for the turn in flight
    goalActive,   \* the session has an active goal
    attempts,     \* starts of each step
    reruns,       \* reruns the person asked for, each step
    retries,      \* "try again" of a Blocked step, each step
    req,          \* each request id: the command it carries, or "none"
    delivered,    \* how often each request id reached the host
    seen,         \* request ids the host answered
    effects,      \* effects of each request id
    restarts, msgs,
    badPrompt, badAuth, lateBlock, outOfOrder

vars == <<loop, st, how, ph, fails, turns, bcount, repairs, reported, flight,
          personWaits, goalActive, attempts, reruns, retries, req, delivered,
          seen, effects, restarts, msgs, badPrompt, badAuth, lateBlock,
          outOfOrder>>

Min(a, b) == IF a < b THEN a ELSE b

TypeOK ==
    /\ loop \in {"Ready", "Running", "Paused", "Blocked", "Completed", "Cancelled"}
    /\ st \in [Steps -> {"Pending", "Running", "Blocked", "Completed", "Skipped"}]
    /\ how \in [Steps -> {"none", "exit0", "verdict", "mark", "invalid"}]
    /\ ph \in {"work", "verdict"}
    /\ fails \in 0..AskMax /\ turns \in 0..MaxTurns /\ bcount \in 0..(MaxTurns + 1)
    /\ repairs \in 0..RepairMax
    /\ reported \in BOOLEAN /\ personWaits \in BOOLEAN /\ goalActive \in BOOLEAN
    /\ flight \subseteq {"person", "loop", "goal"}
    /\ req \in [Reqs -> Kinds \cup {"none"}]
    /\ delivered \in [Reqs -> 0..2] /\ seen \subseteq Reqs
    /\ effects \in [Reqs -> 0..3]

Init ==
    /\ loop = "Ready"
    /\ st = [i \in Steps |-> "Pending"] /\ how = [i \in Steps |-> "none"]
    /\ ph = "work" /\ fails = 0 /\ turns = 0 /\ bcount = 0 /\ repairs = 0
    /\ reported = FALSE /\ flight = {} /\ personWaits = FALSE
    /\ goalActive = FALSE
    /\ attempts = [i \in Steps |-> 0] /\ reruns = [i \in Steps |-> 0]
    /\ retries = [i \in Steps |-> 0]
    /\ req = [r \in Reqs |-> "none"] /\ delivered = [r \in Reqs |-> 0]
    /\ seen = {} /\ effects = [r \in Reqs |-> 0]
    /\ restarts = 0 /\ msgs = 0
    /\ badPrompt = FALSE /\ badAuth = FALSE /\ lateBlock = FALSE
    /\ outOfOrder = FALSE

----------------------------------------------------------------------------
\* What the machine reads off the steps.

Open(i) == st[i] \notin Settled

FirstOpen ==
    IF \E i \in Steps : Open(i)
    THEN CHOOSE i \in Steps : Open(i) /\ \A j \in 1..(i - 1) : ~Open(j)
    ELSE 0

\* The steps the machine can start next.
Candidates ==
    IF OrderChecked
    THEN IF FirstOpen = 0 THEN {} ELSE {FirstOpen}
    ELSE {i \in Steps : st[i] \in {"Pending", "Running"}}

RunningStep == IF FirstOpen # 0 /\ st[FirstOpen] = "Running" THEN FirstOpen ELSE 0

AnyBlocked == \E i \in Steps : st[i] = "Blocked"
BlockedStep == CHOOSE i \in Steps : st[i] = "Blocked"
AnyBlockedNext == \E i \in Steps : st'[i] = "Blocked"

\* The command's effect on the loop, as one relation for the person's
\* commands (by request id) and for the model's calls of the same names.
Applicable(k) ==
    CASE k = "start"    -> loop = "Ready" /\ ~goalActive
      [] k = "pause"    -> loop = "Running"
      [] k = "resume"   -> loop = "Paused" /\ ~goalActive
      [] k = "cancel"   -> loop \in {"Running", "Paused", "Blocked"}
      [] k = "stopStep" -> /\ loop = "Running" /\ "loop" \in flight
                           /\ RunningStep # 0 /\ Kind[RunningStep] = "msg"
      [] k = "tryAgain" -> loop = "Blocked" /\ AnyBlocked
      [] k = "markDone" -> loop = "Blocked" /\ AnyBlocked
      [] k = "skip"     -> loop = "Blocked" /\ AnyBlocked
      [] k = "rerun"    -> /\ loop \in {"Completed", "Cancelled"} /\ ~goalActive
                           /\ \A i \in Steps : st[i] \in Settled
                           /\ st[1] = "Completed"

\* Sets loop, st, how, retries and reruns.
Effect(k) ==
    CASE k = "start" -> loop' = "Running"
                        /\ UNCHANGED <<st, how, retries, reruns>>
      [] k = "pause" -> loop' = "Paused"
                        /\ UNCHANGED <<st, how, retries, reruns>>
      [] k = "resume" -> loop' = "Running"
                         /\ UNCHANGED <<st, how, retries, reruns>>
      [] k = "cancel" -> loop' = "Cancelled"
                         /\ UNCHANGED <<st, how, retries, reruns>>
      [] k = "stopStep" ->
            \* The turn in flight winds down; what it says decides nothing.
            IF StopBlocks
            THEN /\ st' = [st EXCEPT ![RunningStep] = "Blocked"]
                 /\ loop' = "Blocked" /\ UNCHANGED <<how, retries, reruns>>
            ELSE /\ loop' = "Paused" /\ UNCHANGED <<st, how, retries, reruns>>
      [] k = "tryAgain" ->
            /\ st' = [st EXCEPT ![BlockedStep] = "Pending"]
            /\ how' = [how EXCEPT ![BlockedStep] = "none"]
            /\ retries' = [retries EXCEPT ![BlockedStep] = @ + 1]
            /\ loop' = "Running" /\ UNCHANGED reruns
      [] k = "markDone" ->
            /\ st' = [st EXCEPT ![BlockedStep] = "Completed"]
            /\ how' = [how EXCEPT ![BlockedStep] = "mark"]
            /\ loop' = "Running" /\ UNCHANGED <<retries, reruns>>
      [] k = "skip" ->
            /\ st' = [st EXCEPT ![BlockedStep] = "Skipped"]
            /\ loop' = "Running" /\ UNCHANGED <<how, retries, reruns>>
      [] k = "rerun" ->
            /\ st' = [st EXCEPT ![1] = "Pending"]
            /\ how' = [how EXCEPT ![1] = "none"]
            /\ reruns' = [reruns EXCEPT ![1] = @ + 1]
            /\ loop' = "Running" /\ UNCHANGED retries

\* Everything a command or a call of the model leaves alone.
Rest0 == <<ph, fails, turns, bcount, repairs, reported, flight, personWaits,
           goalActive, attempts, req, delivered, seen, effects, restarts, msgs,
           badPrompt, lateBlock, outOfOrder>>

----------------------------------------------------------------------------
\* The person: messages and commands. A command carries a request id and can
\* reach the host more than once; the host answers each id one time.

PersonMsg ==
    /\ msgs < MaxMsgs
    /\ msgs' = msgs + 1 /\ personWaits' = TRUE
    /\ UNCHANGED <<loop, st, how, ph, fails, turns, bcount, repairs, reported,
                   flight, goalActive, attempts, reruns, retries, req,
                   delivered, seen, effects, restarts, badPrompt, badAuth,
                   lateBlock, outOfOrder>>

Send(r, k) ==
    /\ req[r] = "none"
    /\ PersonStops \/ k \notin {"pause", "cancel", "stopStep"}
    /\ req' = [req EXCEPT ![r] = k]
    /\ UNCHANGED <<loop, st, how, ph, fails, turns, bcount, repairs, reported,
                   flight, personWaits, goalActive, attempts, reruns, retries,
                   delivered, seen, effects, restarts, msgs, badPrompt,
                   badAuth, lateBlock, outOfOrder>>

Deliver(r) ==
    /\ req[r] # "none" /\ delivered[r] < 2
    /\ delivered' = [delivered EXCEPT ![r] = @ + 1]
    /\ IF r \in seen
       THEN UNCHANGED <<loop, st, how, retries, reruns, seen, effects, lateBlock>>
       ELSE /\ seen' = seen \cup {r}
            /\ IF Applicable(req[r])
               THEN /\ Effect(req[r])
                    /\ effects' = [effects EXCEPT ![r] = @ + 1]
                    \* A stop that leaves its step anything but Blocked, or
                    \* the loop anything but Blocked, blocked it late.
                    /\ lateBlock' = (lateBlock \/ (req[r] = "stopStep"
                                    /\ (loop' # "Blocked" \/ ~AnyBlockedNext)))
               ELSE UNCHANGED <<loop, st, how, retries, reruns, effects, lateBlock>>
    /\ UNCHANGED <<ph, fails, turns, bcount, repairs, reported, flight,
                   personWaits, goalActive, attempts, req, restarts, msgs,
                   badPrompt, badAuth, outOfOrder>>

\* The session's goal: refused while a loop drives the thread, and a loop
\* does not start while a goal does.
SetGoal ==
    /\ ~goalActive /\ loop \notin {"Running", "Paused", "Blocked"}
    /\ goalActive' = TRUE
    /\ UNCHANGED <<loop, st, how, ph, fails, turns, bcount, repairs, reported,
                   flight, personWaits, attempts, reruns, retries, req,
                   delivered, seen, effects, restarts, msgs, badPrompt,
                   badAuth, lateBlock, outOfOrder>>

\* The host restarts: the turn in flight is lost; the journal keeps the rest.
Restart ==
    /\ restarts < MaxRestarts /\ restarts' = restarts + 1
    /\ flight' = {} /\ reported' = FALSE
    /\ seen' = IF DedupDurable THEN seen ELSE {}
    /\ st' = IF RestartKeepsProgress THEN st
             ELSE [i \in Steps |-> IF st[i] = "Completed" THEN "Pending" ELSE st[i]]
    /\ how' = IF RestartKeepsProgress THEN how
              ELSE [i \in Steps |-> IF st[i] = "Completed" THEN "none" ELSE how[i]]
    /\ UNCHANGED <<loop, ph, fails, turns, bcount, repairs, personWaits,
                   goalActive, attempts, reruns, retries, req, delivered,
                   effects, msgs, badPrompt, badAuth, lateBlock, outOfOrder>>

----------------------------------------------------------------------------
\* Turns of the person and of the goal.

PersonTurnStart ==
    /\ personWaits /\ flight = {}
    /\ flight' = {"person"} /\ personWaits' = FALSE
    /\ UNCHANGED <<loop, st, how, ph, fails, turns, bcount, repairs, reported,
                   goalActive, attempts, reruns, retries, req, delivered,
                   seen, effects, restarts, msgs, badPrompt, badAuth,
                   lateBlock, outOfOrder>>

PersonTurnEnds ==
    /\ "person" \in flight
    /\ flight' = flight \ {"person"}
    /\ UNCHANGED <<loop, st, how, ph, fails, turns, bcount, repairs, reported,
                   personWaits, goalActive, attempts, reruns, retries, req,
                   delivered, seen, effects, restarts, msgs, badPrompt,
                   badAuth, lateBlock, outOfOrder>>

GoalTurnStart ==
    /\ goalActive /\ flight = {}
    /\ flight' = {"goal"}
    /\ UNCHANGED <<loop, st, how, ph, fails, turns, bcount, repairs, reported,
                   personWaits, goalActive, attempts, reruns, retries, req,
                   delivered, seen, effects, restarts, msgs, badPrompt,
                   badAuth, lateBlock, outOfOrder>>

GoalTurnEnds ==
    /\ "goal" \in flight
    /\ flight' = flight \ {"goal"}
    /\ goalActive' \in BOOLEAN
    /\ UNCHANGED <<loop, st, how, ph, fails, turns, bcount, repairs, reported,
                   personWaits, attempts, reruns, retries, req, delivered,
                   seen, effects, restarts, msgs, badPrompt, badAuth,
                   lateBlock, outOfOrder>>

----------------------------------------------------------------------------
\* The loop's machine.

\* A loop prompt: it starts a message step or goes on with it, and the
\* conversation's agent takes a turn of origin `Loop`.
LoopPrompt(i) ==
    /\ loop = "Running" /\ Kind[i] = "msg" /\ i \in Candidates
    /\ st[i] \in {"Pending", "Running"}
    /\ ExclusiveTurns => flight = {}
    /\ PersonFirst => ~personWaits
    /\ badPrompt' = (badPrompt \/ loop # "Running" \/ personWaits)
    /\ outOfOrder' = (outOfOrder \/ \E j \in 1..(i - 1) : Open(j))
    /\ flight' = flight \cup {"loop"} /\ reported' = FALSE
    /\ IF st[i] = "Pending"
       THEN /\ st' = [st EXCEPT ![i] = "Running"]
            /\ attempts' = [attempts EXCEPT ![i] = @ + 1]
            /\ ph' = "work" /\ fails' = 0 /\ turns' = 1 /\ bcount' = 0
       ELSE /\ turns' = Min(turns + 1, MaxTurns)
            /\ UNCHANGED <<st, attempts, ph, fails, bcount>>
    /\ UNCHANGED <<loop, how, repairs, personWaits, goalActive, reruns,
                   retries, req, delivered, seen, effects, restarts, msgs,
                   badAuth, lateBlock>>

\* A command step starts, and its command runs (outside any turn).
CmdStart(i) ==
    /\ loop = "Running" /\ Kind[i] = "cmd" /\ i \in Candidates
    /\ st[i] = "Pending"
    /\ outOfOrder' = (outOfOrder \/ \E j \in 1..(i - 1) : Open(j))
    /\ st' = [st EXCEPT ![i] = "Running"]
    /\ attempts' = [attempts EXCEPT ![i] = @ + 1]
    /\ repairs' = 0
    /\ UNCHANGED <<loop, how, ph, fails, turns, bcount, reported, flight,
                   personWaits, goalActive, reruns, retries, req, delivered,
                   seen, effects, restarts, msgs, badPrompt, badAuth,
                   lateBlock>>

\* The command ends. Exit 0 completes the step. A failure earns the one
\* repair, then the step is Blocked.
CmdExit(i, ok) ==
    /\ Kind[i] = "cmd" /\ st[i] = "Running" /\ loop \in {"Running", "Paused"}
    /\ IF ok
       THEN /\ st' = [st EXCEPT ![i] = "Completed"]
            /\ how' = [how EXCEPT ![i] = "exit0"]
            /\ UNCHANGED <<loop, repairs>>
       ELSE IF repairs < RepairMax
            THEN /\ repairs' = repairs + 1 /\ UNCHANGED <<loop, st, how>>
            ELSE /\ st' = [st EXCEPT ![i] = "Blocked"] /\ loop' = "Blocked"
                 /\ UNCHANGED <<how, repairs>>
    /\ UNCHANGED <<ph, fails, turns, bcount, reported, flight, personWaits,
                   goalActive, attempts, reruns, retries, req, delivered,
                   seen, effects, restarts, msgs, badPrompt, badAuth,
                   lateBlock, outOfOrder>>

\* Every step settled.
Finish ==
    /\ loop = "Running" /\ \A i \in Steps : st[i] \in Settled
    /\ loop' = "Completed"
    /\ UNCHANGED <<st, how, ph, fails, turns, bcount, repairs, reported,
                   flight, personWaits, goalActive, attempts, reruns, retries,
                   req, delivered, seen, effects, restarts, msgs, badPrompt,
                   badAuth, lateBlock, outOfOrder>>

\* A turn of origin `Loop` ends. When the running message step has no valid
\* verdict from it, the machine takes a verdict turn, and asks again after an
\* answer that is not valid; after the third such answer, or at the end of
\* the step's turn budget, the step is Blocked.
LoopTurnEnds ==
    /\ "loop" \in flight
    /\ flight' = flight \ {"loop"} /\ reported' = FALSE
    /\ LET i == FirstOpen
           nextFails == IF ph = "work" THEN 0 ELSE fails + 1
           exhausted == BoundedAsks /\ (nextFails >= AskMax \/ turns >= MaxTurns)
       IN IF loop = "Running" /\ i # 0 /\ Kind[i] = "msg" /\ st[i] = "Running"
             /\ ~reported
          THEN /\ ph' = "verdict" /\ fails' = Min(nextFails, AskMax)
               /\ IF exhausted
                  THEN st' = [st EXCEPT ![i] = "Blocked"] /\ loop' = "Blocked"
                  ELSE UNCHANGED <<st, loop>>
          ELSE UNCHANGED <<st, loop, ph, fails>>
    /\ UNCHANGED <<how, turns, bcount, repairs, personWaits, goalActive,
                   attempts, reruns, retries, req, delivered, seen, effects,
                   restarts, msgs, badPrompt, badAuth, lateBlock, outOfOrder>>

----------------------------------------------------------------------------
\* The model's calls, in a turn of origin `o`. The machine decides by the
\* origin; the tool and the prompt do not matter.

MayStartOrResume(o) == o = "person" \/ ~OriginChecked
MayDecide(o) == ~OriginChecked    \* cancel, unblock: a person's command only
MayEditProtected(o) == o = "person" \/ ~OriginChecked   \* with approval

Called(o) == badAuth' = (badAuth \/ o = "loop")

ModelPause(o) ==
    /\ o \in flight /\ o # "goal" /\ PersonStops
    /\ Applicable("pause") /\ Effect("pause")
    /\ UNCHANGED <<ph, fails, turns, bcount, repairs, reported, flight,
                   personWaits, goalActive, attempts, req, delivered, seen,
                   effects, restarts, msgs, badPrompt, badAuth, lateBlock,
                   outOfOrder>>

ModelStartOrResume(o, k) ==
    /\ o \in flight /\ o # "goal" /\ k \in {"start", "resume"}
    /\ MayStartOrResume(o) /\ Applicable(k) /\ Effect(k) /\ Called(o)
    /\ UNCHANGED <<ph, fails, turns, bcount, repairs, reported, flight,
                   personWaits, goalActive, attempts, req, delivered, seen,
                   effects, restarts, msgs, badPrompt, lateBlock, outOfOrder>>

ModelCancelOrUnblock(o, k) ==
    /\ o \in flight /\ o # "goal"
    /\ k \in {"cancel", "tryAgain", "markDone", "skip", "stopStep"}
    /\ MayDecide(o) /\ Applicable(k) /\ Effect(k) /\ Called(o)
    /\ UNCHANGED <<ph, fails, turns, bcount, repairs, reported, flight,
                   personWaits, goalActive, attempts, req, delivered, seen,
                   effects, restarts, msgs, badPrompt, lateBlock, outOfOrder>>

\* A change of a protected step has no state in this model but the record of
\* who made it.
ModelEditProtected(o) ==
    /\ o \in flight /\ o # "goal" /\ MayEditProtected(o) /\ Called(o)
    /\ UNCHANGED <<loop, st, how, ph, fails, turns, bcount, repairs, reported,
                   flight, personWaits, goalActive, attempts, reruns, retries,
                   req, delivered, seen, effects, restarts, msgs, badPrompt,
                   lateBlock, outOfOrder>>

\* `loop report` with `done` and its evidence.
ModelReportDone(o) ==
    /\ o \in flight /\ o # "goal" /\ loop \in {"Running", "Paused"}
    /\ RunningStep # 0
    /\ ReportChecked => (o = "loop" /\ Kind[RunningStep] = "msg")
    /\ st' = [st EXCEPT ![RunningStep] = "Completed"]
    /\ how' = [how EXCEPT ![RunningStep] = "verdict"]
    /\ reported' = TRUE
    /\ UNCHANGED <<loop, ph, fails, turns, bcount, repairs, flight,
                   personWaits, goalActive, attempts, reruns, retries, req,
                   delivered, seen, effects, restarts, msgs, badPrompt,
                   badAuth, lateBlock, outOfOrder>>

\* `loop report` with `blocked`: the policy blocks the step when `blocked`
\* came `BlockedAfter` times in sequence.
ModelReportBlocked ==
    /\ "loop" \in flight /\ loop = "Running" /\ RunningStep # 0
    /\ Kind[RunningStep] = "msg"
    /\ bcount < MaxTurns + 1
    /\ bcount' = bcount + 1 /\ reported' = TRUE
    /\ lateBlock' = (lateBlock \/ bcount + 1 < BlockedAfter)
    /\ IF bcount + 1 >= BlockedAfter
       THEN st' = [st EXCEPT ![RunningStep] = "Blocked"] /\ loop' = "Blocked"
       ELSE UNCHANGED <<st, loop>>
    /\ UNCHANGED <<how, ph, fails, turns, repairs, flight, personWaits,
                   goalActive, attempts, reruns, retries, req, delivered,
                   seen, effects, restarts, msgs, badPrompt, badAuth,
                   outOfOrder>>

\* An answer or call that is not a valid verdict: the machine says what is
\* wrong and changes nothing (ValidatedVerdict), or takes it for `done`.
ModelAnswersInvalid ==
    /\ "loop" \in flight /\ loop = "Running" /\ RunningStep # 0
    /\ Kind[RunningStep] = "msg"
    /\ IF ValidatedVerdict
       THEN UNCHANGED vars
       ELSE /\ st' = [st EXCEPT ![RunningStep] = "Completed"]
            /\ how' = [how EXCEPT ![RunningStep] = "invalid"]
            /\ reported' = TRUE
            /\ UNCHANGED <<loop, ph, fails, turns, bcount, repairs, flight,
                           personWaits, goalActive, attempts, reruns, retries,
                           req, delivered, seen, effects, restarts, msgs,
                           badPrompt, badAuth, lateBlock, outOfOrder>>

----------------------------------------------------------------------------
Next ==
    \/ PersonMsg \/ PersonTurnStart \/ PersonTurnEnds
    \/ \E r \in Reqs, k \in Kinds : Send(r, k)
    \/ \E r \in Reqs : Deliver(r)
    \/ SetGoal \/ GoalTurnStart \/ GoalTurnEnds \/ Restart
    \/ \E i \in Steps : LoopPrompt(i) \/ CmdStart(i)
    \/ \E i \in Steps, ok \in BOOLEAN : CmdExit(i, ok)
    \/ Finish \/ LoopTurnEnds
    \/ \E o \in {"person", "loop"} : ModelPause(o) \/ ModelEditProtected(o)
                                     \/ ModelReportDone(o)
    \/ \E o \in {"person", "loop"}, k \in {"start", "resume"} : ModelStartOrResume(o, k)
    \/ \E o \in {"person", "loop"}, k \in {"cancel", "tryAgain", "markDone", "skip", "stopStep"} :
          ModelCancelOrUnblock(o, k)
    \/ ModelReportBlocked \/ ModelAnswersInvalid

\* The machine's own steps are fair: a turn ends, a prompt that is due is
\* sent, a command ends. The person and the model may never act.
Fairness ==
    /\ WF_vars(\E i \in Steps : LoopPrompt(i))
    /\ WF_vars(\E i \in Steps : CmdStart(i))
    /\ WF_vars(\E i \in Steps, ok \in BOOLEAN : CmdExit(i, ok))
    /\ WF_vars(Finish) /\ WF_vars(LoopTurnEnds)
    /\ WF_vars(PersonTurnStart) /\ WF_vars(PersonTurnEnds)
    /\ WF_vars(GoalTurnStart) /\ WF_vars(GoalTurnEnds)

Spec == Init /\ [][Next]_vars /\ Fairness

----------------------------------------------------------------------------
OneDriverInFlight == Cardinality(flight) <= 1
NoPromptWhenNotDue == ~badPrompt
CommandStepNeedsExit ==
    \A i \in Steps : Kind[i] = "cmd" /\ st[i] = "Completed" => how[i] \in {"exit0", "mark"}
CompletedStepsStay ==
    \A i \in Steps : attempts[i] <= 1 + reruns[i] + retries[i]
ItemsInOrder == ~outOfOrder
LoopTurnsHaveNoAuthority == ~badAuth
OneEffectPerRequest == \A r \in Reqs : effects[r] <= 1
BlockedAtOnce == ~lateBlock /\ (AnyBlocked => loop \in {"Blocked", "Cancelled"})
MessageStepNeedsAVerdict ==
    \A i \in Steps : Kind[i] = "msg" /\ st[i] = "Completed" => how[i] \in {"verdict", "mark"}

\* With no pause or cancel of a person, a Running loop comes to an end of its
\* own: Completed, or Blocked for a person.
LoopSettles == (loop = "Running") ~> (loop \in {"Completed", "Blocked"})
==============================================================================
