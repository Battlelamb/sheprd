# Tamarin model of the sheprd-tunnel version 2 handshake

This directory contains two independent Tamarin theories:

- [`admission.spthy`](admission.spthy) checks [draft 1 local admission](#draft-1-local-admission):
  how one peer commits a pin and enforces its minimum version across concurrent connections.
- [`tunnel_v2.spthy`](tunnel_v2.spthy) models the **draft 0** handshake and its variants.
  The [summary](#summary) and [results](#results) below describe that theory only.

## Draft 1 local admission

Run the standalone theory directly, not through `prove.sh` or `expected.txt`:

```sh
cd crates/sheprd-tunnel/model
tamarin-prover admission.spthy --prove +RTS -N4 -RTS
```

Tamarin 1.12.0 with Maude 3.5.1 reported all wellformedness checks successful and
`verified` for each of the following on [draft 1](../SPEC.md). Check the summary for all
11 names and their results, not just the command's exit status.

| All-traces lemma | What holds in the model |
| --- | --- |
| `unique_identity` | A lookup slot is bound at most once, to one full identity. |
| `commit_matches_pin_and_approval` | Every commit matches its exact prior approval and a binding in place by commit time. |
| `offer_spent_once` | At most one candidate commits per offer, across all slots. |
| `no_new_v1_after_upgrade` | Even a pending v1 handshake cannot be admitted after the local minimum becomes 2. |
| `no_start_after_upgrade` | Neither role starts v1 after that change, on any route. |
| `v2_commits_floor` | Both local v2 admission and successful v2 enrollment write minimum 2 in the same transaction. |

| Exists-trace lemma | Reachable example, not a guarantee of progress |
| --- | --- |
| `both_roles_can_abandon_pending` | Pending dialer and listener operations on different routes are abandoned across an upgrade. |
| `open_v1_can_finish` | An already admitted v1 session finishes after upgrade. |
| `concurrent_approvals_can_commit_one` | Two different keys have approval before a fresh slot binds to one and admits v2. |
| `repeat_pin_can_complete` | Two approvals of the identical pin commit and v2 can proceed. |
| `pairing_upgrades_pending_peer_only` | Enrollment supersedes pending v1 work for that peer while another peer can still use v1. |

**Mapping and limits.** For §§3 and 7, `x` denotes one stable local store slot for an X25519
lookup key, and `(x,k)` identifies the pin including the ML-KEM key. The slot holds the minimum
because the binding is immutable in this model. A linear `Empty` fact serializes first binding;
`Unused` serializes offer consumption. For §§4.5 and 9, `Begin_V1` checks the floor at selection
or first read. `Admit_V1` checks it again in the transaction that exposes the channel. The only
restriction, `latest_write`, gives reads the most recent preceding write for the slot. It does
not require writes to be monotonic. Atomic transactions and consistent slot resolution across
roles and routes are **assumptions** an implementation must satisfy.

A verified handshake, authentic legacy binding and approval are inputs. The theory does not
model network messages, secrets, cryptographic checks, expiry, grants, revocation, rotation,
process crashes or actual persistent storage. It checks safety, not prompt cancellation or
liveness. It neither imports the handshake theory nor proves the two theories compose.

## Draft 0 handshake

A symbolic model of the **draft 0** specification of sheprd-tunnel version 2, for the
[Tamarin prover](https://tamarin-prover.com). It covers sections 4 (handshake), 4.5 and 5
(confirmation record, first records) and 9 (coexistence with version 1) of
`sheprd-tunnel-v2-spec.md`, and states one lemma for each row of that spec's section 1.1 in each
variant the table claims.

The current [specification (draft 1)](../SPEC.md) incorporates the
[proposed changes](#proposed-spec-changes). References to “the draft” below mean draft 0.
`RECHECK` models the listener's second version check and `UNIQUEPIN` models pin uniqueness.
These are separate configurations, not a verification of draft 1 as a whole.

**What a result here means.** "Verified" means Tamarin 1.12.0 printed `verified` for that lemma in
this model, under the [abstractions](#abstractions-and-what-they-could-hide) below. It is a
statement about the model, not about an implementation, and not a computational proof. Nothing is
reported as verified that the prover did not print.

## Summary

| Claim | Outcome |
| --- | --- |
| Every row of section 1.1, session mode, in each variant the table claims | **Verified** |
| Every row of section 1.1, pairing mode, in each variant the table claims | **Verified** |
| Key-compromise impersonation, both directions, both modes | **Verified** |
| The same session lemmas with version 1 running beside version 2, and with both modes in one theory | **Verified** |
| Section 9.4: "a listener whose minimum is 2 never reaches established through v1 for that key" | **Refuted as worded**: a v1 handshake read before the first v2 session can be established after it. Verified with a second check ([finding 1](#1-the-downgrade-claim-of-section-94-is-false-as-worded)) |
| A session under a pinned X25519 key is the pinned device's, once pairing can add pins | **Not settled**: verified with one pin per X25519 key; without that rule the prover did not terminate, and found the first half of an attack ([finding 2](#2-two-pins-for-one-x25519-key)) |
| Identity hiding as indistinguishability; computational soundness; anything about records beyond the first; enrolment (9.5) | **Not expressed** ([what the model cannot express](#what-the-model-cannot-express)) |

Three sanity lemmas, which ask for an attack that should exist once an assumption is dropped,
did not terminate. They are listed in [Results](#results) and bear on no claim.

## Files

| File | Holds |
| --- | --- |
| `tunnel_v2.spthy` | The theory: primitives, the Noise symmetric state as macros, key setup, the adversary, the rules after message 2, and the `#include`s below |
| `rules_session.spthy`, `lemmas_session.spthy` | Session mode (`-D=SESSION`) |
| `rules_pairing.spthy`, `lemmas_pairing.spthy` | Pairing mode (`-D=PAIRING`) |
| `rules_v1.spthy`, `lemmas_v1.spthy` | Version 1 sessions as built, and section 9 (`-D=V1`, with `SESSION`) |
| `lemmas_common.spthy` | Lemmas that hold in every mode: state order, use once, binding, record integrity |
| `lemmas_storepin.spthy` | Sessions after a pairing that left a pin (`-D=STOREPIN`, with `SESSION` and `PAIRING`) |
| `prove.sh` | Proves lemmas one at a time, each with a timeout, and compares each result with the recorded one |
| `expected.txt` | The recorded results that are not "verified", and the lemmas a run skips, each with its reason |
| `test_prove.sh` | Tests `prove.sh`'s guard against included files that Tamarin silently truncates |

## How to run it

Install Tamarin (this also installs Maude and Graphviz). Recent Homebrew refuses formulae of a
third-party tap until they are trusted, and Tamarin depends on two more from its own tap:

```sh
brew tap tamarin-prover/tap
brew trust --formula tamarin-prover/tap/maude
brew trust --formula tamarin-prover/tap/libbuddy
brew install tamarin-prover/tap/tamarin-prover
```

The results below are from Tamarin 1.12.0 with Maude 3.5.1 on macOS (arm64). `prove.sh` also
needs GNU `timeout` (`brew install coreutils`).

```sh
cd crates/sheprd-tunnel/model
./prove.sh SESSION                         # every lemma of session mode
./prove.sh PAIRING                         # every lemma of pairing mode
./prove.sh SESSION,V1                      # sessions with version 1 beside them
./prove.sh SESSION,PAIRING                 # both modes in one theory
./prove.sh SESSION,V1,RECHECK              # section 9 with the proposed second check
./prove.sh SESSION,PAIRING,STOREPIN,UNIQUEPIN   # pins from pairing, one per X25519 key
./prove.sh -t 600 SESSION session_executable session_dialer_auth_pq   # chosen lemmas
```

`prove.sh` prints one line per lemma: a status, what the prover said (`verified`, `falsified`,
`timeout` or `error`), the number of proof steps, and seconds. It keeps Tamarin's full output,
with the proof or the trace, in a log per lemma. On an exists-trace lemma `verified` means a
trace was found and `falsified` means none exists.

The status compares the result with the one recorded in `expected.txt`: `ok` when it is the
same, `CHANGED` when it is not, `skipped` for a lemma the run leaves out. A run exits 0 when
nothing is `CHANGED` or in error. **That means the model still gives the results recorded
here, the two findings included. It does not mean every claim of the spec holds.**

Two kinds of line in `expected.txt` deserve a look before trusting a green run:

- **`falsified`**, four lines: exists-trace lemmas that ask for an attack, in the configurations
  with a proposed change (`RECHECK`, `UNIQUEPIN`). No trace is the wanted outcome there.
- **`skip`**: lemmas whose search is known not to end, and lemmas not meant for a
  configuration. A skip is not a pass. Six lemmas are skipped because the prover does not
  finish: the 9.4 claim as worded (refuted by three other lemmas), the two that would settle
  [finding 2](#2-two-pins-for-one-x25519-key), and three sanity lemmas. To try one anyway, name
  it on the command line.

`./prove.sh -n FLAGS` lists what a run would try and skip without proving anything. The header
of `prove.sh` has the options. Most lemmas take 10 to 100 seconds; the four `_tight_` lemmas
that are tried take 5 to 11 minutes each. One lemma directly:

```sh
tamarin-prover tunnel_v2.spthy -D=SESSION --derivcheck-timeout=0 --prove=session_dialer_auth_pq
tamarin-prover interactive tunnel_v2.spthy -D=SESSION --derivcheck-timeout=0   # to read a trace
```

Flags, each given as `-D=NAME` (to `prove.sh`: comma-separated):

| Flag | Effect |
| --- | --- |
| `SESSION`, `PAIRING` | Include that mode's rules and lemmas |
| `V1` | Include version 1 sessions and section 9's minimum version. Needs `SESSION` |
| `RECHECK` | With `V1`: the proposed second minimum-version check, when a v1 session is established |
| `STOREPIN` | With `SESSION` and `PAIRING`: an established pairing leaves a pin that sessions use |
| `UNIQUEPIN` | With `STOREPIN`: the proposed rule of one pin per X25519 key |
| `EXACTHASH` | The handshake hash exactly as specified; slow (see [abstraction 5](#abstractions-and-what-they-could-hide)) |

Three things to know before changing the model:

- **Some syntax errors in an included file are silent.** Tamarin drops the rest of that file and
  reports nothing: a rule that lost its colon takes the rules and restrictions after it along,
  and every proof then runs against a smaller model. `prove.sh` reads the source for the chosen
  flags and stops unless every rule, restriction and lemma in it is among those Tamarin kept,
  and every line starting in the first column starts something it knows. Keep to the layout
  that relies on: items start in the first column, their bodies are indented, and `#ifdef`
  takes one flag. `./test_prove.sh` tests the guard in a few seconds. One such error to know:
  `heuristic={...}` in a lemma's attributes must be followed by a space or `]` on the same
  line.
- **Do not pass `--heuristic`.** It replaces the tactic each lemma names, and most lemmas then do
  not terminate.
- **The derivation check needs time.** Tamarin's wellformedness check gives up after 5 seconds
  and warns that results "might be wrong". Given enough time it passes (see
  [Results](#results)); `prove.sh` turns the check off to save that time on every lemma.

## What is modelled, and where

| Spec | Model |
| --- | --- |
| 2, primitives | `functions` and `equations` in `tunnel_v2.spthy`; X25519 is Tamarin's `diffie-hellman` |
| 2, symmetric state | Macros `MixHash`, `MixKeyCk` / `MixKeyK`, `MixKeyAndHashCk` / `T` / `K`, `Encrypt`, `MixHashCt` (EncryptAndHash is `Encrypt` then `MixHashCt`), `SplitD` / `SplitL` |
| 3, identity and fingerprint | `Register_Identity`; macro `Fingerprint` |
| 3, route and purpose | Public names `$route`, `$purpose`, chosen freely by each side |
| 3, pairing secret and psk | `Pairing_Offer` (a fresh `~s`, shown with the X25519 key and fingerprint); `pskof(~s)` |
| 3, what each side holds | `!Static` (own keys), `!Identity` (the dialer's pin of a listener), `!Pin` (the listener's pin of a dialer, from `Pin_Dialer`), `!OfferShown` / `!OfferOpen` |
| 4.1 | `h0`, `h1`, `h2`, `ck0` in every handshake rule |
| 4.2, the dialer writes message 1 | `Dial_Session`, `Dial_Pairing` |
| 4.2, "Listener, on message 1" | `Listen_Session_Read`, `Listen_Pairing_Read`: the **pending** fact |
| 4.2 step 3, and 4.3 | `Listen_Session_Accept` (needs `!Pin`), `Listen_Pairing_Accept`: the **unconfirmed** fact |
| 4.3 "Dialer, on message 2", 4.4, 4.5 | `Dial_Session_Finish`, `Dial_Pairing_Finish`: check, final `MixKey(hash)`, split, confirmation record |
| 4.5, unconfirmed to established | `Listen_Confirm`: the **established** facts. `Listen_Abort` for every other outcome |
| 4.6 | Actions `DialerDone` and `ListenerEstablished`, carrying the context, `hash`, `k_d`, `k_l` |
| 5, records | `Dialer_Send`, `Listener_Receive`, `Listener_Send`, `Dialer_Receive`: the first data record each way |
| 9 | `rules_v1.spthy`: `V1_*` rules and the restrictions on the minimum version |

The header of `rules_session.spthy` maps each token of messages 1 and 2 to the numbered value of
`h`, `ck` and `k` it produces; the same number is the same value in the dialer's and the
listener's rule.

**The listener's three states are three different facts**, and only `Listen_Confirm` produces
the facts from which it can send or receive a record, the `ListenerEstablished` action, and the
record of the minimum version. "Unconfirmed grants nothing" is therefore a property of the
rules, stated as `listener_states_in_order`.

### The adversary

It controls the network (Dolev-Yao): it reads, changes, drops, delays, replays and invents every
message. Beyond that:

| Rule | Gives the adversary |
| --- | --- |
| `Reveal_Static_DH`, `Reveal_Static_KEM` | One device's static X25519 secret; its static ML-KEM decapsulation key |
| `Reveal_Ephemeral_DH`, `Reveal_Ephemeral_KEM`, `Reveal_Encapsulation` | One handshake's `e_i` or `e_r`; `dk1`; the secret of `ct1`, `ct2` or `ct3` |
| `Reveal_Pairing_Secret` | `S` of one pairing offer |
| `Reveal_Session_Keys` | `k_d` and `k_l` of one handshake, from the moment its side derived them (for the listener: while still unconfirmed) |
| `Break_X25519` | **X25519 is broken**: the secret of any X25519 public key it can show, static or ephemeral |
| `Break_MLKEM_Key`, `Break_MLKEM_Ciphertext` | **ML-KEM is broken**: the decapsulation key of any encapsulation key it can show; the shared secret of any ciphertext it can show |

The break rules need the public value as input, so a key the network never saw stays out of
reach; without that, "the dialer's static key is hidden" could not be stated with X25519 broken.

A lemma named `_pq` holds against the spec's "quantum" adversary: `Break_X25519` and every
X25519 reveal are free, and no `Break_MLKEM_*` occurs. A lemma named `_cl` holds against the
"classical" one: the reverse. `_both` means both primitives are broken at once. Each lemma lists
the thefts it excludes; everything it does not list belongs to the adversary.

## The reading of the spec that is modelled

Where the draft can be read more than one way, this is the reading the lemmas use.

1. **"Both"** (1.1): the property holds against the `_pq` adversary and against the `_cl`
   adversary, as two lemmas.
2. **"Authenticated"**: agreement on the mode, route, purpose, both full identities, the
   handshake hash, `k_d` and `k_l`. For the listener it is claimed at `Listen_Confirm`, and is
   injective: one established listener per dialer handshake.
3. **"Forward secrecy against later theft of every static key"**: all four static keys may be
   stolen once the claiming side has finished its last handshake step. The ephemeral secrets of
   that handshake are never stolen, which is what "MUST be erased" provides. For pairing the
   lemmas also let `S` be stolen afterwards, which is more than the row asks.
4. **"Dialer's static key hidden"**: the adversary cannot derive the dialer's X25519 public key.
   This is secrecy, not indistinguishability (see
   [What the model cannot express](#what-the-model-cannot-express)).
5. **"The listener learns keys the dialer provably holds"** (pairing): an adversary that knows
   `S` still cannot be established under an honest device's ML-KEM key (X25519 broken) or X25519
   key (ML-KEM broken). For a key the adversary made itself there is nothing to state.
6. **"A replayed first message yields no channel and no confirmed identity"**: one message 1
   leads to at most one established listener, however often it is answered.
7. **"Binding to … version"**: version 1 and version 2 differ in protocol name and prologue. The
   session lemmas are proven again with the version 1 rules present, using the same static keys.
8. **Section 9.4** checks the minimum version where it says: when the listener reads a v1 first
   message. Nothing else checks it.
9. **"It takes `ek_i` from that pin"** (4.2): the spec does not say what a listener holds after a
   pairing presents an X25519 key that is already pinned. By default every pin is authentic and
   there is one per device. With `STOREPIN` a second pin is added and a session may use either.
10. **Pairing offers** do not expire and may be used by any number of handshakes and dialers.
    The spec says to use `S` once; the model gives the adversary more.
11. **Accepting** (4.2 step 3) depends only on the pin in a session, and on nothing in pairing.
    The purpose plays no part in the decision.
12. A device may be dialer and listener with the same static keys.

## Results

Every lemma was proven on its own by `prove.sh` with a limit of 2,400 seconds, four prover
threads each, on an 18-core Mac. For an all-traces lemma the result is *verified*, *falsified*
(the prover printed a counterexample), or *not terminating*. For an exists-trace lemma it is
*trace found* or *no trace exists*. Lemmas marked *Expected* ask for an attack that the spec
itself concedes, or that follows once a stated assumption is dropped; a trace found there is the
wanted outcome. Steps and seconds are from the first configuration; the other columns say only
what the result was there.

The eight configurations were then run once more from the final files, with the lemmas that
do not terminate left out: all 188 results came out as recorded in `expected.txt`.
`downgrade_race_answered_after_upgrade` was added after that run and proven in both `V1`
configurations.

A lemma marked `[reuse]` is assumed by the lemmas after it in the same theory. Each one is
verified in every configuration in which a later lemma uses it, so no result below rests on an
unproven lemma. (`SESSION,V1,RECHECK` only adds a restriction to `SESSION,V1`, which can remove
traces and not add any.) In the two `STOREPIN` configurations every `[reuse]` lemma is hidden
from the lemmas proven there.

**Wellformedness.** With `--derivcheck-timeout=3000`, Tamarin reports "All wellformedness checks
were successful" for `SESSION`, for `PAIRING` and for `SESSION,V1,RECHECK`, which between them
hold every rule except `Store_Pin`. For the `STOREPIN` configurations that run was stopped
after 55 minutes without a result; with the derivation check off, the other wellformedness
checks pass there too.

### Every mode

| Lemma | Adversary | Says | `SESSION` | `PAIRING` | `SESSION,V1` | `SESSION,PAIRING` |
| --- | --- | --- | --- | --- | --- | --- |
| `listener_states_in_order` | – | The listener is established only after it answered, and sends or opens a record only after it is established: unconfirmed grants nothing | verified (15 steps, 12 s) | verified | verified | verified |
| `listener_established_once` | – | One channel per handshake state; no two handshakes share a hash. `[reuse]` | verified (8 steps, 12 s) | verified | verified | verified |
| `binding_same_key_same_context` | any | Row 7. A dialer and a listener with the same `k_d` agree on mode, route, purpose, both identities, the hash and `k_l`. No assumption at all | verified (4 steps, 11 s) | verified | verified | verified |
| `record_integrity_to_listener` | any | Row 1. A data record the listener opens was sealed by the dialer holding that `k_d`, unless the adversary knows `k_d` | verified (10 steps, 12 s) | verified | verified | verified |
| `record_integrity_to_dialer` | any | Row 1. The same for the other direction and `k_l` | verified (5 steps, 13 s) | verified | verified | verified |

### Session mode

`SESSION,V1` adds the version 1 rules, which use the same static keys. `SESSION,PAIRING` has both
modes in one theory, so a message of one mode can be offered to the other. `EXACTHASH` is the
session theory with the handshake hash exactly as specified (abstraction 5). Only the lemmas
shown were tried with it, and `listener_established_once` and `binding_same_key_same_context`,
which were verified too.

| Lemma | Adversary | Says | `SESSION` | `SESSION,V1` | `SESSION,PAIRING` | `SESSION,EXACTHASH` |
| --- | --- | --- | --- | --- | --- | --- |
| `session_executable` (exists-trace) | nothing broken | A session completes, is confirmed, and carries a record each way | trace found (18 steps, 67 s) | trace found | trace found | trace found (18 steps, 407 s) |
| `session_replay_reaches_unconfirmed` (exists-trace) | nothing broken | Row 6, premise. The same message 1 is answered twice: two unconfirmed listeners. *Expected* | trace found (12 steps, 18 s) | trace found | trace found | not run |
| `session_identity_not_forward_secret` (exists-trace) | nothing broken | Row 5, stated limit. Stealing the listener's static keys after the session reveals who dialed. *Expected* | trace found (14 steps, 47 s) | trace found | trace found | not run |
| `session_tight_both_broken` (exists-trace) | both broken | With both primitives broken and nothing stolen, the adversary poses as the listener and knows the keys. *Expected* | trace found (63 steps, 389 s) | not run | not run | not run |
| `session_tight_listener_kem_key_stolen_pq` (exists-trace) | X25519 broken | With the listener's static ML-KEM key stolen, the adversary poses as the listener. *Expected* | trace found (45 steps, 291 s) | not run | not run | not run |
| `session_tight_dialer_kem_key_stolen_pq` (exists-trace) | X25519 broken | With the dialer's static ML-KEM key stolen, the adversary is established as the dialer. *Expected* | not terminating (2,400 s) | not run | not run | not run |
| `session_tight_listener_x25519_key_stolen_cl` (exists-trace) | ML-KEM broken | With the listener's static X25519 key stolen, the adversary poses as the listener. *Expected* | trace found (50 steps, 652 s) | not run | not run | not run |
| `session_tight_dialer_x25519_key_stolen_cl` (exists-trace) | ML-KEM broken | With the dialer's static X25519 key stolen, the adversary is established as the dialer. *Expected* | not terminating (2,400 s) | not run | not run | not run |
| `session_kci_dialer_keys_stolen_pq` | X25519 broken | KCI. With every static key of the dialer stolen, the listener is still authenticated to it. `[reuse]` | verified (44 steps, 28 s) | verified | verified | verified (44 steps, 595 s) |
| `session_kci_dialer_keys_stolen_cl` | ML-KEM broken | The same. `[reuse]` | verified (235 steps, 95 s) | verified | verified | verified (235 steps, 2258 s) |
| `session_kci_listener_keys_stolen_pq` | X25519 broken | KCI. With every static key of the listener stolen, a pinned dialer is still authenticated to it, injectively. `[reuse]` | verified (17 steps, 14 s) | verified | verified | verified (17 steps, 309 s) |
| `session_kci_listener_keys_stolen_cl` | ML-KEM broken | The same. `[reuse]` | verified (32 steps, 17 s) | verified | verified | verified (32 steps, 431 s) |
| `session_listener_auth_pq` | X25519 broken | Row 2. Listener authenticated to dialer: agreement on context, hash and keys | verified (6 steps, 9 s) | verified | verified | not run |
| `session_listener_auth_cl` | ML-KEM broken | Row 2. The same | verified (6 steps, 10 s) | verified | verified | not run |
| `session_dialer_auth_pq` | X25519 broken | Row 3. Dialer authenticated to listener once confirmed: injective agreement on the hash, context and keys | verified (9 steps, 9 s) | verified | verified | verified (9 steps, 201 s) |
| `session_dialer_auth_cl` | ML-KEM broken | Row 3. The same | verified (9 steps, 9 s) | verified | verified | not run |
| `session_key_secrecy_dialer_pq` | X25519 broken | Row 1. The dialer's `k_d` and `k_l` are secret | verified (36 steps, 21 s) | verified | verified | verified (36 steps, 502 s) |
| `session_key_secrecy_dialer_cl` | ML-KEM broken | Row 1. The same | verified (66 steps, 27 s) | verified | verified | verified (66 steps, 699 s) |
| `session_key_secrecy_listener_pq` | X25519 broken | Row 1. The established listener's `k_d` and `k_l` are secret | verified (77 steps, 39 s) | verified | verified | not run |
| `session_key_secrecy_listener_cl` | ML-KEM broken | Row 1. The same | verified (135 steps, 68 s) | verified | verified | not run |
| `session_forward_secrecy_dialer_pq` | X25519 broken | Row 4. The dialer's keys stay secret when both static ML-KEM keys are stolen after the handshake | verified (48 steps, 36 s) | verified | verified | verified (48 steps, 834 s) |
| `session_forward_secrecy_dialer_cl` | ML-KEM broken | Row 4. The same for both static X25519 keys | verified (84 steps, 39 s) | verified | verified | not run |
| `session_forward_secrecy_listener_pq` | X25519 broken | Row 4. The same for the listener's keys | verified (89 steps, 55 s) | verified | verified | verified (89 steps, 1411 s) |
| `session_forward_secrecy_listener_cl` | ML-KEM broken | Row 4. The same | verified (153 steps, 70 s) | verified | verified | not run |
| `session_identity_hidden_pq` | X25519 broken | Row 5. The dialer's X25519 public key is secret while every listener it dialed keeps its static ML-KEM key | verified (13 steps, 12 s) | verified | verified | not run |
| `session_identity_hidden_cl` | ML-KEM broken | Row 5. The same while every listener it dialed keeps its static X25519 key | verified (22 steps, 13 s) | verified | verified | not run |
| `session_replay_not_established_pq` | X25519 broken | Row 6. One message 1 leads to at most one established listener | verified (124 steps, 56 s) | verified | verified | not run |
| `session_replay_not_established_cl` | ML-KEM broken | Row 6. The same | verified (124 steps, 54 s) | verified | verified | not run |

### Pairing mode

| Lemma | Adversary | Says | `PAIRING` | `SESSION,PAIRING` |
| --- | --- | --- | --- | --- |
| `pairing_executable` (exists-trace) | nothing broken | A pairing completes, is confirmed, and carries a record each way | trace found (17 steps, 51 s) | trace found |
| `pairing_replay_reaches_unconfirmed` (exists-trace) | nothing broken | Row 6, premise. The same message 1 is answered twice. *Expected* | trace found (9 steps, 19 s) | trace found |
| `pairing_identity_exposed_pq` (exists-trace) | X25519 broken | Row 5, stated limit ("classical only"). With X25519 broken the adversary reads the dialer's key from message 1. *Expected* | trace found (13 steps, 20 s) | trace found |
| `pairing_tight_secret_stolen` (exists-trace) | nothing broken | An adversary that knows `S`, with nothing broken, is established as a device of its own. *Expected* | trace found (44 steps, 313 s) | not run |
| `pairing_tight_secret_stolen_listener_pq` (exists-trace) | X25519 broken | An adversary that knows `S` and has broken X25519 poses as the listener. *Expected*: the row is claimed classically only | not terminating (2,400 s) | not run |
| `pairing_listener_auth_by_secret_both` | both broken | Row 2, "by the pairing secret". Agreement on context (so on the listener's full identity), hash and keys while `S` is not stolen before the handshake ends. Every static key may be stolen. `[reuse]` | verified (84 steps, 41 s) | verified |
| `pairing_listener_auth_by_x25519_cl` | ML-KEM broken | Row 2, "classical also by the pinned X25519 key". The same agreement when the adversary knows `S` | verified (422 steps, 183 s) | verified |
| `pairing_dialer_auth_by_secret_both` | both broken | Row 3, "by the pairing secret". Injective agreement with a dialer that holds `S`. Every static key may be stolen. `[reuse]` | verified (14 steps, 10 s) | verified |
| `pairing_dialer_holds_kem_key_pq` | X25519 broken | Row 3, "keys the dialer provably holds". Knowing `S` is not enough to be established under an honest device's ML-KEM key | verified (20 steps, 15 s) | verified |
| `pairing_dialer_holds_x25519_key_cl` | ML-KEM broken | Row 3. Nor under an honest device's X25519 key | verified (34 steps, 18 s) | verified |
| `pairing_key_secrecy_dialer_pq` | X25519 broken | Row 1. The dialer's keys are secret while `S` is. Every static key may be stolen | verified (26 steps, 16 s) | verified |
| `pairing_key_secrecy_dialer_cl` | ML-KEM broken | Row 1. The same | verified (26 steps, 16 s) | verified |
| `pairing_key_secrecy_listener_pq` | X25519 broken | Row 1. The established listener's keys are secret while `S` is | verified (55 steps, 30 s) | verified |
| `pairing_key_secrecy_listener_cl` | ML-KEM broken | Row 1. The same | verified (55 steps, 30 s) | verified |
| `pairing_forward_secrecy_dialer_pq` | X25519 broken | Row 4, and more: the dialer's keys stay secret when every static key is stolen at any time and `S` after the handshake | verified (62 steps, 45 s) | verified |
| `pairing_forward_secrecy_dialer_cl` | ML-KEM broken | Row 4. The same | verified (84 steps, 44 s) | verified |
| `pairing_forward_secrecy_listener_pq` | X25519 broken | Row 4. The same for the listener's keys | verified (91 steps, 66 s) | verified |
| `pairing_forward_secrecy_listener_cl` | ML-KEM broken | Row 4. The same | verified (113 steps, 63 s) | verified |
| `pairing_identity_hidden_cl` | ML-KEM broken | Row 5. The dialer's X25519 public key is secret while the listener keeps its static X25519 key | verified (21 steps, 11 s) | verified |
| `pairing_replay_not_established_both` | both broken | Row 6. One message 1 leads to at most one established listener while `S` is not stolen | verified (44 steps, 19 s) | verified |
| `pairing_identity_matches_fingerprint` | any | Row 7. The identity a pairing dialer accepts is the one whose fingerprint it was shown. No assumption at all | verified (6 steps, 9 s) | verified |

### Section 9: coexistence with version 1

`RECHECK` adds the proposed second check of the minimum version, when the v1 session would
become established. With it the claim holds by construction, so that column only shows that the
three traces are gone.

| Lemma | Adversary | Says | `SESSION,V1` | `SESSION,V1,RECHECK` |
| --- | --- | --- | --- | --- |
| `v1_executable` (exists-trace) | nothing broken | A v1 session completes and the listener is established on its first record | trace found (10 steps, 38 s) | trace found (10 steps, 39 s) |
| `v1_then_v2_executable` (exists-trace) | nothing broken | The same two devices hold a v1 session and then a v2 session | trace found (26 steps, 245 s) | trace found (26 steps, 243 s) |
| `v1_dialer_impersonated_pq` (exists-trace) | X25519 broken | Review finding T2, the reason for the minimum version: with X25519 broken and nothing stolen the adversary is established through v1 as a pinned dialer. *Expected* | trace found (29 steps, 82 s) | not run |
| `downgrade_no_v1_established_once_minimum_is_2` | any | **The claim of 9.4 as worded.** Once a listener's minimum for a key is 2 it never reaches established through v1 for that key | **refuted** by the three traces below; the prover's own search for a counterexample did not terminate (900 s, and 1,500 s with tactic `pq`) | verified (2 steps, 10 s) |
| `downgrade_race_honest` (exists-trace) | nothing broken | Counterexample, nothing broken: a v1 handshake read and answered before the first v2 session is established after it | trace found (28 steps, 83 s) | no trace exists (2 steps, 14 s) |
| `downgrade_race_answered_after_upgrade` (exists-trace) | nothing broken | Counterexample, nothing broken: a v1 first message read before the first v2 session is answered, and established, after it. Reading checks the minimum; answering does not | trace found (29 steps, 46 s) | no trace exists (2 steps, 7 s) |
| `downgrade_upgraded_dialer_impersonated_pq` (exists-trace) | X25519 broken | Counterexample as an attack: the adversary opens v1 as the dialer before that dialer's first v2 session and is established after it | trace found (55 steps, 547 s) | no trace exists (2 steps, 12 s) |
| `downgrade_v1_after_v2_was_in_flight` | any | What the read-time check does give: the first message of such a v1 handshake was read before the minimum became 2. It says nothing about when it was answered | verified (373 steps, 130 s) | verified (2 steps, 12 s) |

### Sessions after a pairing that left a pin

`STOREPIN` lets an established pairing add a pin that sessions then use. `UNIQUEPIN` adds the
proposed rule that a listener holds one pin per X25519 key. The session lemmas above are not
proven in these configurations: they speak of a pinned dialer whose keys the model generated,
and here a pin may hold keys the adversary chose.

| Lemma | Adversary | Says | `SESSION,PAIRING,STOREPIN` | with `UNIQUEPIN` |
| --- | --- | --- | --- | --- |
| `storepin_session_under_pinned_x25519_key_pq` | X25519 broken | A listener holds the authentic pin of an honest device. Every session it establishes under that device's X25519 key is that device's | not terminating (2,400 s) | verified (59 steps, 56 s) |
| `storepin_adversary_adds_pin_under_pinned_x25519_key_pq` (exists-trace) | X25519 broken | First half of the counterexample: knowing a pairing secret, the adversary pairs under that X25519 key with an ML-KEM key of its own, so the listener holds two pins for it | trace found (51 steps, 67 s) | no trace exists (2 steps, 4 s) |
| `storepin_adversary_pairs_under_pinned_x25519_key_pq` (exists-trace) | X25519 broken | The whole counterexample: it then holds a session under that X25519 key | not terminating (stopped by the operating system after 2,326 s, most likely for memory; 2,400 s reached in the run before) | no trace exists (2 steps, 4 s) |

## Findings

Two lemmas did not come out verified. Neither is a row of section 1.1.

### 1. The downgrade claim of section 9.4 is false as worded

**Lemma.** `downgrade_no_v1_established_once_minimum_is_2`: if a listener's minimum version for
a dialer's key became 2 at some moment, no v1 session for that key is established after it.

**Result.** Refuted by three traces the prover found (`downgrade_race_honest`, 28 steps;
`downgrade_race_answered_after_upgrade`, 29 steps; `downgrade_upgraded_dialer_impersonated_pq`,
55 steps). Each is the negation of the lemma with more conjuncts, so each is a counterexample
to it. The prover's own search for a counterexample,
started from the lemma, did not terminate.

**Why.** Section 9.4 checks the minimum when the listener *reads* a v1 first message. A v1
handshake that passed that check is still open when the minimum changes, and nothing looks
again: not when the listener answers, which is a later step of its own, and not when the first
record arrives.

**Trace, nothing broken** (`downgrade_race_honest`):

1. The dialer, whose stored version for this listener is still 1, sends a v1 first message.
   The listener reads it, finds the key's minimum is 1, and answers.
2. The same dialer and listener complete a v2 session and the listener confirms it. The
   listener's minimum for that key is now 2.
3. The first record of the v1 handshake arrives. The listener's v1 session is established.

**The same with the answer after the upgrade** (`downgrade_race_answered_after_upgrade`): the
listener reads the v1 first message at minimum 1 and has not answered yet when the v2 session
of step 2 is established. It then answers the pending v1 handshake, at minimum 2, and is
established on its first record.

**Trace, X25519 broken, nothing stolen** (`downgrade_upgraded_dialer_impersonated_pq`):

1. The adversary knows the dialer's X25519 public key (published in the model; in practice it is
   in any recorded v1 first message, which v1 protects with X25519 alone) and computes its
   secret. It sends the listener a v1 first message as that dialer, who never dials v1 itself.
   The listener reads it at minimum 1 and answers.
2. The real dialer and the listener establish their first v2 session. Minimum 2.
3. The adversary computes the v1 keys (it broke the listener's v1 ephemeral key as well) and
   sends the first record. The listener is established through v1 with the adversary, under the
   upgraded dialer's key.

**How much it matters.** Little, but the sentence is the spec's stated defence against "an
adversary who can break X25519 … impersonating an upgraded dialer through v1", and it does not
hold. The window is one handshake deadline. An adversary able to do this could also have
completed the v1 handshake just before the upgrade, and the spec says nothing about v1 sessions
that are already established when the minimum becomes 2: they stay. So the honest statement is
weaker than the draft's: from the moment the minimum is 2, no *new* v1 first message gets past
being read (`downgrade_v1_after_v2_was_in_flight`). One read before that moment can still be
answered and established after it.

**With the proposed change** (`-D=RECHECK`): the lemma is verified and none of the three traces
exists.
That is by construction, since the change is the lemma; the point of the run is that the model
has no other way round it.

### 2. Two pins for one X25519 key

**Lemma.** `storepin_session_under_pinned_x25519_key_pq`, with pairing able to add pins
(`-D=STOREPIN`): a listener holds the authentic pin of an honest device; then every session it
establishes under that device's X25519 key was dialed by that device. X25519 broken, the
device's ML-KEM key not stolen.

**Result.** Not terminating in 2,400 seconds, and so neither verified nor falsified by the
prover. Two things the prover did print:

- `storepin_adversary_adds_pin_under_pinned_x25519_key_pq`, trace found (51 steps): an adversary
  that knows a pairing secret of the listener and has broken X25519 completes a pairing that
  presents the honest device's X25519 key with an ML-KEM key of its own. The listener then holds
  two pins for that X25519 key.
- With `-D=UNIQUEPIN` (one pin per X25519 key) the lemma is verified, and neither that trace nor
  the whole attack exists.

**The rest, argued by hand, not by the prover.** After that pairing the adversary holds both
secrets of the second pin: the X25519 secret because X25519 is broken, the ML-KEM secret because
it made the key. A session in which it dials under that X25519 key and the listener takes
`ek_i` from the second pin is then an ordinary session of a dialer that holds its keys, which
`session_executable` shows completes. The prover's search for this whole trace
(`storepin_adversary_pairs_under_pinned_x25519_key_pq`) did not terminate either.

**Why.** Pairing proves possession of each half of an identity under that half's own primitive
(`pairing_dialer_holds_x25519_key_cl`, `pairing_dialer_holds_kem_key_pq`). With X25519 broken
the X25519 half proves nothing, so an identity is then only as good as its ML-KEM half. But
several places in the draft name a dialer by its X25519 key alone: "the key MUST be one it has
pinned, and it takes `ek_i` from that pin" (4.2), "check its X25519 half equals the key in the
message" (8), "authorize on the dialer's static key" (7), "that key's minimum" (9.4). The draft
does not say what a listener does when pairing presents an X25519 key it has already pinned
with a different ML-KEM key.

**How much it matters.** It needs both a broken X25519 and a pairing secret of the listener, and
whoever has a pairing secret can already pair a device of its own. What this adds is acting
under an *existing* device's key, with whatever that device was approved for, and if the store
replaces rather than adds, locking that device out. It is a gap in what the draft specifies,
found while modelling, not a failure of a claim in section 1.1.

## Proposed spec changes

In order of weight. The first two follow from the findings; the others are places where the
model had to choose a reading, or shows the draft could say more.

1. **Section 9.4: check the minimum version again when a v1 handshake would become
   established**, and drop it if the minimum is now 2. A check when the listener answers is
   not enough: a handshake answered just before the upgrade would still be established after
   it. Say what happens to v1 sessions with a peer that are already established when its
   minimum becomes 2 (close them, or state that they keep v1's guarantees until they end).
   Reword the last sentence of 9.4 to what then holds. Add the test vector: v1 first message,
   then a v2 session to established, then the v1 first record, which MUST be refused.
2. **Section 9.1: the dialer does the same.** A dialer with a v1 handshake open when its first
   v2 session with that listener is established MUST abandon the v1 handshake. The draft only
   forbids sending v1 afterwards.
3. **Sections 3, 4.2, 7 and 8: one pinned identity per X25519 key, and name a dialer by its
   full identity.** A listener MUST NOT hold two pinned identities with the same X25519 key. A
   pairing that presents an X25519 key already pinned with a different ML-KEM key MUST be
   refused, or treated as replacing that device after its own approval, never added silently.
   Authorization, the minimum version of 9.4, and any record of a peer are keyed by the full
   identity or its fingerprint; section 7's "authorize on the dialer's static key" should say
   so. Add the negative test vector.
4. **Section 4.5: say that an unconfirmed listener's `k_d` and `k_l` are erased when the
   handshake ends without confirmation.** Every dialer authentication lemma needs "the keys of
   this handshake were not stolen before it was confirmed": whoever has the `k_d` of an
   unconfirmed listener can confirm a replayed first message. Section 4.4 lists what to erase
   after a handshake that succeeds; it does not cover one that is dropped.
5. **Section 1.1, pairing rows: the draft may claim more.** Both authentication rows hold with
   X25519 and ML-KEM broken at once, since they rest on `S` alone
   (`pairing_listener_auth_by_secret_both`, `pairing_dialer_auth_by_secret_both`). Forward
   secrecy in pairing also survives the theft of `S` after the handshake
   (`pairing_forward_secrecy_*`). And say which pairing rows assume that the adversary does not
   know `S` before the handshake ends: all of them except the classical listener
   authentication, the classical identity hiding, and "keys the dialer provably holds".
6. **Section 1.1, "dialer's static key hidden": say which property is meant**, secrecy of the
   key or indistinguishability of two dialers. Only the first is checked here.
7. **Open question 2** (the handshake hash as associated data of the confirmation record): in
   this model it adds nothing. `binding_same_key_same_context` holds with no assumption at all:
   two sides with the same `k_d` have the same hash and context. The caveat is abstraction 4:
   the model's AEAD is key-committing and ChaCha20-Poly1305 is not. Because `k_d` comes from
   both `ck` and `hash`, equal `k_d` should still force equal keys at every step, but that
   argument is not one this model can check.
8. **Open question 3** (does the listener's `skem` in pairing earn its bytes): what it buys is
   `pairing_dialer_holds_kem_key_pq`. Without it a listener would pin an ML-KEM key the dialer
   never proved it holds. The model did not try the handshake without it.
9. **Open question 4** (encrypting `ct1`, `ct2`, `ct3`, `ek1`): not tried. One consequence to
   weigh: with `ct3` in clear, hiding the dialer's identity would rest on ML-KEM ciphertexts
   not revealing the key they were made for.

## Abstractions and what they could hide

Every result above holds only under these.

1. **Perfect symbolic cryptography.** Terms, not bit strings. `H` has no collisions and no
   structure; the three HKDF outputs are unrelated free functions. The question the review's T4
   asks about the combiner (HMAC-SHA-256 as a dual PRF, keyed by a public salt) is assumed here,
   not examined. So is every concrete bound.
2. **X25519 is an ideal prime-order group.** Tamarin's Diffie-Hellman theory has no small
   subgroup, no all-zero output, no non-canonical encoding and no twist. The spec's zero check
   and its refusal of small-order keys are therefore not exercised: the model cannot show that
   they are needed, nor find one that is missing.
3. **ML-KEM is public-key encryption of a secret the encapsulator chooses.**
   `kemenc(K, ek)` opens to `K` with the matching key, and to nothing otherwise.
   - This is a KEM with *no binding property*: an adversary that knows `K` can encapsulate the
     same `K` to another key, and can choose `K`. The lemmas hold regardless, which supports the
     spec's aim that the combiner should not lean on ML-KEM's own binding (review T4). It does
     not show that some weaker real KEM would be safe.
   - Hidden: implicit rejection (a malformed ciphertext here aborts, where ML-KEM returns a
     pseudo-random secret), decapsulation failure, `KEM.Check` and malformed encapsulation keys,
     whether IND-CPA is enough for `ek1`, and whether a ciphertext reveals the key it was made
     for. The last does not matter while `ct3` is sent encrypted; it would if open question 4
     were answered by sending the ciphertexts in clear.
4. **AEAD is ideal, and key-committing.** A ciphertext opens under exactly one key, nonce and
   associated data. ChaCha20-Poly1305 is not key-committing: someone who knows two keys can make
   one ciphertext that opens under both. An attack built on that, such as two parties with
   different chaining keys accepting one message, is invisible here. Nonce reuse, the 64-bit
   counter, and plaintext lengths are not modelled.
5. **The handshake hash after a ciphertext is `H(c)`, not `H(h ‖ c)`** (`MixHashCt`). The
   ciphertext already carries `h` as associated data, so the exact term holds `h` twice and
   doubles with each of the seven ciphertexts. Honest parties only hash a ciphertext they sealed
   or opened under their own `h`, so two of them agree on `H(c)` exactly when they would agree
   on `H(h ‖ c)`. The adversary gains a little: it can extend a hash from the ciphertext alone.
   That makes no all-traces lemma easier to prove; an exists-trace lemma could in principle
   gain a trace from it. `-D=EXACTHASH` restores the exact term.
   Twelve session lemmas were proven again with it, among them the four `[reuse]` lemmas, key
   secrecy and forward secrecy: each verified in the same number of steps, about twenty times
   more slowly. The other session lemmas, and pairing, were not tried with it.
6. **Records are the confirmation record and one data record each way.** No rekeying, `CLOSE`,
   truncation, padding, length limits, or the `sending` / `receiving` flags of section 5; no
   later counters, so reordering and replay inside a channel are not examined. Section 6's
   framing and every length check are absent: fields are tuples, and parsing is unambiguous by
   construction.
7. **Out-of-band channels are authentic.** The dialer's pin of a listener, the listener's pin of
   a dialer, and the fingerprint and X25519 key in a pairing offer are always the real ones.
   Enrolment of a v1 dialer's ML-KEM key (9.5) and how a peer learns of v2 (9.3) are not
   modelled, so the claim "post-quantum dialer authentication from the first v2 session onward"
   is not examined.
8. **Honest keys only, except in pairing.** A session listener's pins are identities generated
   by the model's own rule (their secrets may then be stolen). A pairing listener accepts any
   keys the adversary sends. Maliciously formed static keys in session mode appear only with
   `STOREPIN`.
9. **Erasure is assumed, not checked.** A lemma that excludes the theft of an ephemeral secret
   is relying on its erasure. Theft of intermediate state (`ck`, `h`, the `k` of a handshake in
   progress) has no rule of its own.
10. **No time.** Deadlines, rate limits, expiry of `S`, and "600 seconds" do not exist.
    `Listen_Abort` lets the listener give up at any moment.
11. **The proof search is guided.** Two tactics (`pq`, `cl`) order Tamarin's goals, and seven
    lemmas are marked `[reuse]` (one common, four of session mode, two of pairing), so later
    lemmas may use them. A tactic cannot make a false lemma verify. A reused lemma is an
    assumption until it is itself verified, in the same configuration; see
    [Results](#results).

## What the model cannot express

- **Computational claims**: IND-CCA and IND-CPA, the dual-PRF assumption, hybrid combiner
  proofs, any bound. A second cryptographer's review and, ideally, a computational proof
  (CryptoVerif, or a pen-and-paper reduction in the style of PQNoise) are still needed.
- **Identity hiding as indistinguishability.** The lemmas say the adversary cannot compute the
  dialer's public key. They do not say it cannot tell two known dialers apart, which is the
  usual meaning. That needs observational equivalence (Tamarin's `--diff` mode) and a model
  built for it.
- **"Every failure looks the same to the dialer"**, traffic volume, timing, padding.
- **Availability**: the cost of unauthenticated work, deadlines, caps.
- **Properties of code**: that `Unconfirmed` has no `seal`, that a handshake cannot be finished
  twice, constant-time checks, erasure, the three implementations agreeing. The model has these
  as rules; it says nothing about Rust, Swift or Kotlin.
- **Deniability, and healing after compromise**: non-goals of the spec.
