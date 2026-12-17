# Sheprd tunnel, version 2: draft 1

**Proposal only.** The [implemented protocol](src/lib.rs) is v1. This draft is for review,
not deployment. See [Before this ships](#before-this-ships).

Draft 1 keeps draft 0's handshake bytes. It changes when a peer may admit a v1 session
(§9), how a full identity is pinned (§3), and what to erase on abort (§4.5). The
[Tamarin model](model/README.md) covers draft 0 and tests two of these rules separately:
`RECHECK` for the listener and `UNIQUEPIN` for the pin store. It does not verify draft 1
as a whole, a concrete cryptographic construction or any implementation.

The key words MUST, MUST NOT, SHOULD and MAY are as in RFC 2119 and RFC 8174.

## 1. Purpose

Two peers share a reliable, ordered byte stream that an untrusted party (a relay) carries and can
read, change, drop, delay, record and replay. The **listener** has a long-term identity the
**dialer** already knows in session mode. Pairing uses an out-of-band offer to enroll a new peer.
The goal in either mode is an authenticated, encrypted channel inside that stream.

Version 2 exists to close four gaps in version 1:

| Gap in v1 | v2 |
| --- | --- |
| No post-quantum forward secrecy: the only KEM key is static | An ephemeral ML-KEM-768 exchange in every handshake |
| Authenticating the dialer and hiding its static key in sessions rely on X25519 alone | The listener encapsulates to the dialer's pinned ML-KEM key; the dialer's X25519 key is sent under a hybrid key |
| Key confirmation is a convention of one I/O wrapper | A confirmation record is part of the handshake |
| The final transcript hash is not an input to the traffic key derivation | The transcript hash is mixed into the keys |

### 1.1 Security goals

**Either** means two separate goals: one assuming X25519 remains secure even if ML-KEM
fails, the other assuming ML-KEM remains secure even if X25519 fails. Both assume secure
symmetric primitives, authentic initial pins or offers, fresh randomness and no disclosure of
this handshake's ephemeral or traffic secrets, including while awaiting confirmation.

| Goal | Session | Pairing |
| --- | --- | --- |
| Confidentiality and integrity of records | Either | Either |
| Listener authenticated to dialer | Either | Possession of `S`; independently, the offered X25519 key when X25519 holds |
| Dialer authenticated to listener after confirmation | Either, against a unique full pin | Possession of `S`, not prior device authorization |
| Forward secrecy after later disclosure of all static secrets | Either | Either, even with later disclosure of `S` |
| Dialer's X25519 public key kept secret from the network | Either | X25519 only |
| At most one established listener per message 1, even if answered repeatedly | Either | Either |
| Agreement on version, mode, route, purpose, both identities, handshake hash and directional keys | Either | Either |

In pairing, assume `S` remains secret until completion. The [pairing results](model/README.md#results)
support authentication by `S` even with both public-key primitives broken. That is not a claim
of forward secrecy in that case. Without secrecy of `S`, the independent X25519 listener check
and X25519 identity protection still depend on X25519, and proof of possession of each dialer
key depends on its own primitive. Neither key alone identifies an approved device.

“Later” means after the side claiming forward secrecy finishes its last handshake step and
erases its ephemeral secrets. Identity protection concerns deriving a previously unknown public
key from the exchange, not distinguishing known dialers, hiding relay metadata or protecting
that key after disclosure of the listener's static secrets.

### 1.2 Non-goals

- Hiding traffic volume or timing. Records are padded to 256-byte buckets and nothing more.
- Availability. Whoever carries the stream can cut it.
- Healing after a compromise of session keys. Rekeying is one-way.
- Deniability.
- Version negotiation. A dialer chooses the version before it sends anything (section 9).

## 2. Primitives and notation

Protocol names and quoted labels are ASCII bytes without a terminator unless `\0` is shown
(one zero byte). `empty` is a zero-length byte string. Lengths exclude the framing prefix.

| Name | Definition |
| --- | --- |
| `DH(k, P)` | X25519 (RFC 7748). An all-zero output MUST abort the handshake (RFC 7748 §6.1), checked in constant time |
| `KEM` | ML-KEM-768 (FIPS 203). Encapsulation key 1,184 bytes, ciphertext 1,088, shared secret 32. Static decapsulation keys are kept as the 64-byte seed `d ‖ z` |
| `KEM.Check(ek)` | FIPS 203 §7.2 encapsulation key check (length and modulus). A key that fails MUST abort |
| `AEAD(k, n, ad, m)` | ChaCha20-Poly1305 (RFC 8439). Nonce: four zero bytes, then `n` as 64 bits little-endian. Tag 16 bytes |
| `H` | SHA-256 |
| `HKDF(ck, ikm, i)` | As Noise revision 34 §4.3 with HMAC-SHA-256: `t = HMAC(ck, ikm)`, `o1 = HMAC(t, 0x01)`, `o2 = HMAC(t, o1 ‖ 0x02)`, `o3 = HMAC(t, o2 ‖ 0x03)`; the first `i` outputs |
| `‖` | Concatenation |

The symmetric state is Noise's, with the same names (revision 34 §5.2):

```text
MixHash(d):         h = H(h ‖ d)
MixKey(d):          ck, k = HKDF(ck, d, 2); n = 0
MixKeyAndHash(d):   ck, t, k = HKDF(ck, d, 3); MixHash(t); n = 0
EncryptAndHash(p):  c = AEAD(k, n, h, p); n = n + 1; MixHash(c); output c
DecryptAndHash(c):  p = AEAD-open(k, n, h, c) or abort; n = n + 1; MixHash(c); output p
```

Each message starts with a clear ephemeral X25519 public key. Every `EncryptAndHash` uses a
key and emits ciphertext followed by the tag. Use FIPS 203 decapsulation, including implicit
rejection; do not signal a separate ciphertext validity result.

This is **not** a registered Noise pattern. It uses Noise IK's DH tokens and adds KEM tokens with
the meaning they have in the Noise HFS draft (`e1`, `ekem1`) and in PQNoise (`skem`).

## 3. Identities and inputs

**Identity.** Unchanged from v1, so existing pins of a listener stay valid:

```text
identity     = X25519 public key (32) ‖ ML-KEM-768 encapsulation key (1,184)        1,216 bytes
fingerprint  = H("sheprd-tunnel/identity/v1\0" ‖ identity)                            32 bytes
```

The label names the identity format, not the tunnel version. Importing an identity MUST run
`KEM.Check` and MUST refuse an X25519 key of small order.

**Pins.** A peer is the full identity or its fingerprint. Use that identifier for authorization,
version policy and device records. The X25519 public key is only a lookup index. A store MUST
map it to at most one full identity. A pairing with the same X25519 bytes and a different ML-KEM
key MUST be refused, not appended or silently substituted. Key replacement requires a separate,
explicitly approved rotation procedure outside this protocol.

Enforce uniqueness atomically at commit, including across concurrent approvals. Re-enrolling
the identical identity MUST NOT reset its minimum version or grant additional permissions.

**Route.** 32 bytes naming the stream's rendezvous point. In Sheprd it is the relay route. An
application without one uses 32 bytes of its own choosing, fixed per listener.

**Purpose.** A UTF-8 label of 1–16 bytes without NUL, right-padded with zeros to 16 bytes,
or 16 zeros for none. Reject invalid encodings; never truncate. Compare the encoded bytes.
Message 1 binds the purpose to the transcript and lets a listener serving several protocols on
one route learn the requested purpose before answering.

**Pairing secret.** 32 uniformly random bytes, `S`, delivered out of band (a QR code or a link).
The handshake uses only

```text
psk = HKDF-SHA-256(salt = empty, IKM = S, info = "sheprd-tunnel/v2/pairing/psk", L = 32)   (RFC 5869)
```

Anything else an application derives from `S` MUST use the same call with its own `info` label.
Except for delivery to the intended peer in the protected offer, `S` MUST NOT be transmitted,
even as a claim token inside the channel. Use distinct `info` labels for application keys.

**Modes.**

| Mode | Byte | Protocol name |
| --- | --- | --- |
| Session | `0x01` | `SheprdTunnel2_Session_25519+MLKEM768_ChaChaPoly_SHA256` |
| Pairing | `0x02` | `SheprdTunnel2_Pairing_25519+MLKEM768_ChaChaPoly_SHA256` |

**What each side holds before the handshake.**

| | Session | Pairing |
| --- | --- | --- |
| Dialer | Its static keys; the listener's full identity, pinned | Its static keys; the listener's X25519 key and fingerprint; `S` |
| Listener | Its static keys; for each dialer it accepts, that dialer's full identity, pinned | Its static keys; `S` |

## 4. Handshake

Names: `s_i`, `s_r` are the static X25519 keys of dialer and listener; `e_i`, `e_r` the ephemeral
ones; `ek_i`, `ek_r` the static ML-KEM encapsulation keys; `ek1` the dialer's ephemeral ML-KEM
encapsulation key, with decapsulation key `dk1`.

### 4.1 Initialization, both sides

```text
h  = H(protocol name)
ck = h
MixHash("sheprd-tunnel/v2\0" ‖ mode byte ‖ route ‖ fingerprint of the listener's identity)
MixHash(s_r public)
```

The prologue is 82 bytes, every field of fixed length. The listener's ML-KEM key is bound through
the fingerprint, which is all a pairing dialer has.

### 4.2 Message 1, dialer to listener

```text
e        e_i = fresh X25519 key
         write e_i public; MixHash(e_i public); MixKey(e_i public)
es       MixKey(DH(e_i, s_r))
skem     [session only]
         (ct1, K1) = KEM.Encaps(ek_r)
         write EncryptAndHash(ct1); MixKey(K1)
e1       (ek1, dk1) = KEM.KeyGen()
         write EncryptAndHash(ek1)
s        write EncryptAndHash(s_i public)
ss       MixKey(DH(s_i, s_r))
payload  session:  write EncryptAndHash(0x02 ‖ purpose)
         pairing:  write EncryptAndHash(0x02 ‖ purpose ‖ ek_i)
```

| Field | Session | Pairing |
| --- | --- | --- |
| `e_i` | 32 | 32 |
| `ct1` + tag | 1,104 | — |
| `ek1` + tag | 1,200 | 1,200 |
| `s_i` + tag | 48 | 48 |
| payload + tag | 33 | 1,217 |
| **Total** | **2,417** | **2,497** |

**Listener, on message 1.** It MUST refuse any other length. It runs the same steps with
`DecryptAndHash`, decapsulating `ct1` with its static key in a session. It MUST then, before
answering:

1. run `KEM.Check(ek1)`, and in pairing `KEM.Check(ek_i)`;
2. require the payload's first byte to be `0x02`;
3. validate the purpose and check permission to answer. In a session, resolve `s_i public`
   to exactly one pinned identity, check that identity's permission for the purpose and take
   `ek_i` only from that pin. In pairing, require a live offer, check the candidate identity
   against §3 and permit only enrollment, not access to an existing device's grants.

On failure the listener sends nothing and closes the stream. This does not guarantee uniform
timing. A pending message can be a replay; it grants no authority and proves no liveness.

### 4.3 Message 2, listener to dialer

```text
e        e_r = fresh X25519 key
         write e_r public; MixHash(e_r public); MixKey(e_r public)
ee       MixKey(DH(e_r, e_i))
se       MixKey(DH(e_r, s_i))                     dialer computes DH(s_i, e_r)
ekem1    (ct2, K2) = KEM.Encaps(ek1)
         write EncryptAndHash(ct2); MixKey(K2)
skem     (ct3, K3) = KEM.Encaps(ek_i)
         write EncryptAndHash(ct3); MixKey(K3)
psk      [pairing only] MixKeyAndHash(psk)
payload  session:  write EncryptAndHash(0x02)
         pairing:  write EncryptAndHash(0x02 ‖ ek_r)
```

| Field | Session | Pairing |
| --- | --- | --- |
| `e_r` | 32 | 32 |
| `ct2` + tag | 1,104 | 1,104 |
| `ct3` + tag | 1,104 | 1,104 |
| payload + tag | 17 | 1,201 |
| **Total** | **2,257** | **3,441** |

**Dialer, on message 2.** It MUST refuse any other length. It runs the same steps with
`DecryptAndHash`, decapsulating `ct2` with `dk1` and `ct3` with its static key, and MUST erase
`dk1` and `e_i` afterwards. It MUST require the payload's first byte to be `0x02`. In pairing it
MUST also run `KEM.Check(ek_r)` and require

```text
H("sheprd-tunnel/identity/v1\0" ‖ s_r public ‖ ek_r) = the fingerprint it was given
```

and only then treat `s_r public ‖ ek_r` as a candidate pin subject to §§3 and 7. On any failure
it closes the stream and sends no confirmation.

### 4.4 Finishing

Both sides:

```text
hash = h                                 the handshake hash, for channel binding
MixKey(hash)
k_d, k_l = HKDF(ck, empty, 2)            k_d: dialer to listener; k_l: listener to dialer
```

Each direction starts its counter at zero. Erase all intermediate handshake secrets. Retain
only the traffic keys, `hash` and the public context needed for admission and channel binding.

### 4.5 Confirmation

The dialer's first record (section 5) MUST be a **confirmation record**: flags `CONFIRM`, length
zero. It is 272 bytes and uses counter zero of `k_d`. The dialer MUST send it before exposing
application I/O. It MAY send data immediately afterwards. Its first data record uses counter one;
the listener's first record uses counter zero of `k_l`. No acknowledgement is implied.

The listener, after sending message 2, is **unconfirmed**. In that state it:

- MUST NOT send any record;
- MUST NOT give the application a channel, the handshake hash, or the dialer's identity as
  authenticated;
- MUST NOT record that the dialer was seen, store a pin, or start work on the dialer's behalf;
- MUST bound the wait with one deadline that also covers reading message 1.

Only a valid confirmation before the deadline permits the listener to become **established**.
Recheck that the same session pin and permission or pairing offer is still valid at admission.
Any other first record, failed open, expired deadline, cancellation, policy refusal or end of
stream aborts the handshake. A side that aborts MUST erase its remaining handshake secrets
and any derived `k_d` and `k_l`, including those held by an unconfirmed listener.
An abort grants nothing. A later `CONFIRM` on an established channel is malformed.

Confirmation demonstrates possession of the dialer's sending key under the assumptions of §1.1.
It is not a substitute for approval of a new identity.

### 4.6 What the application receives

| Side | Session | Pairing |
| --- | --- | --- |
| Dialer, after verifying message 2 and sending confirmation | Channel, `hash`, listener's pinned identity | Channel, `hash`, listener's verified candidate identity, for enrollment only |
| Listener, after confirmation | Channel, `hash`, dialer's pinned identity, purpose | Channel, `hash`, dialer's candidate identity (`s_i public ‖ ek_i`), purpose, for enrollment only |

`hash` is unique to the handshake. An inner protocol that authenticates with its own keys SHOULD
sign or MAC `hash` so its proof cannot be moved to another channel.

## 5. Records

The record layout follows v1, with a new `CONFIRM` flag. Each direction has its own key and
counter.

```text
plaintext = flags (1) ‖ length (2, big-endian) ‖ data (length bytes) ‖ zero bytes
            padded to the smallest multiple of 256 bytes that fits
record    = AEAD(k, n, empty, plaintext); n = n + 1
```

| Flag | Value | Meaning |
| --- | --- | --- |
| `REKEY` | `0x01` | The sender replaces its sending key after this record; the receiver replaces its receiving key after opening it |
| `CLOSE` | `0x02` | The sender's last record. Length MUST be zero |
| `CONFIRM` | `0x04` | The handshake's confirmation (4.5). No other flag, length zero |

- `length` is at most 16,384. Before opening, require a record of `256 × b + 16` bytes for
  integer `b` from 1 through 65, and exactly 272 for confirmation.
- Require the smallest fitting bucket, a valid data length and all-zero padding. Reject unknown
  flags and combinations. A data record has flags zero or `REKEY` and MAY be empty. `CLOSE`
  and `CONFIRM` each stand alone with zero data length.

**Rekeying.** `k = first 32 bytes of AEAD(k, 2^64 − 1, empty, 32 zero bytes)`. The counter is not
reset. Count data records per sending key, starting at zero after split or rekey. Confirmation
consumes a nonce but does not count as data. A sender MUST set `REKEY` on the 2^20th data
record under that key and SHOULD set it on the first data record sent at least 600 seconds
after split or rekey, by a monotonic clock. The flagged record uses the old key. The receiver
acts on the authenticated flag alone. Counter value 2^64 − 1 MUST NOT be used for a record.

**State.** Each side keeps `sending` and `receiving`, both true at the start.

| Event | Effect |
| --- | --- |
| A record fails to open, or is malformed | Both false. The channel is dead; nothing more is sealed or opened |
| A `CLOSE` record opens | `receiving` false. A later record is an error, and makes `sending` false |
| A `CLOSE` record is sealed | `sending` false |
| The stream ends while `receiving` is true | A truncation. It MUST be reported as an error, not as a normal end |

A channel is cleanly closed when each side has sealed and opened a `CLOSE`.

**Use once.** A handshake state produces one channel, and a channel's keys and counters exist in
one place. An implementation MUST prevent a second finish attempt, independent copies of live
cipher state and concurrent reuse of a counter. Failure consumes the handshake too.

## 6. Framing

On the stream, each handshake message and each record is preceded by its length as 16 bits,
big-endian. A reader MUST check the length against what it expects before reading the body:
exactly the handshake message's length for the mode, 272 for confirmation or a permitted
record size from §5 (272 to 16,656 bytes).

## 7. Requirements on applications

- Authorize the full pinned identity for the requested purpose, never an X25519 lookup key alone
  or any identity asserted by the carrier.
- Store a candidate pin only after the local confirmation step and explicit approval of that full
  identity. Enforce §3 again at commit. Neither a failed nor a cancelled enrollment changes pins.
- Generate `S` from the operating system's random source. Protect the offer's confidentiality
  and authenticity, set an expiry and allow at most one successful enrollment per offer. The
  listener MUST commit the dialer's pin and consume the offer atomically.
- Bound unauthenticated work: a deadline per handshake and a cap on handshakes in progress.
  Budget for two DH exchanges and, in a session, one decapsulation before the listener can
  check the dialer's pin. Answering adds two DH exchanges and two encapsulations.
- A listener MAY keep the `e_i` values it has answered within the deadline window and refuse a
  repeat. This saves work; it is not needed for security.
- Static keys need storage, rotation and revocation, which this protocol does not provide.
- Padding is not traffic-analysis resistance. Do not describe it as such.

## 8. Implementation notes

- All randomness (X25519 keys, `KEM.KeyGen`, `KEM.Encaps`) comes from the operating system.
- Secrets to erase: `e_i`, `e_r`, `dk1`, `K1`–`K3`, `psk`, `ck`, every intermediate `k`, and
  replaced traffic keys on rekey.
- The following API sketch separates caller-visible states. It is not the current Rust API:

  ```text
  Dialer:    Initiator::{session, pairing}  ->  (Initiator, message 1)
             Initiator::finish(message 2)   ->  Confirming + confirmation record
             Confirming::sent()             ->  Established
  Listener:  Responder::read(message 1)     ->  Pending { lookup key, purpose, [candidate] }
             Pending::accept(policy)        ->  (message 2, Unconfirmed)
             Unconfirmed::confirm(record, policy) -> Established
  ```

  Each transition consumes its input state. Neither `Confirming` nor `Unconfirmed` exposes
  application I/O, the hash or an authenticated identity. The stream adapter calls `sent` only
  after writing the whole confirmation. In session mode, retain the exact pin used to answer
  and check it is still authorized at establishment. Pairing yields an enrollment channel only.

## 9. Coexistence with version 1

Neither version negotiates on the wire. Establishment is a **local** decision: the peers need
not observe completion at the same time.

1. **Dialer.** Select a permitted version before message 1. Never retry v1 after v2 failure,
   timeout or an unauthenticated signal. Recheck the minimum before exposing any v1 channel,
   even if the dial began earlier. Abandon outstanding v1 handshakes when the minimum rises to 2.
2. **Listener.** Dispatch on the first frame's body length: 1,185 (v1 session), 97 (v1 pairing),
   2,417 (v2 session), 2,497 (v2 pairing). Reject other lengths and modes inconsistent with
   local policy. Length selects a parser, not permission. Never fall through to a second parser.
3. **Capabilities.** Accept v2 support only from an authenticated offer, an established channel
   or a verified signed record bound to that peer. Do not trust the carrier. Enable v2 sessions
   only with a full pin on each side. A pairing offer selects its version before use.
4. **Minimum version.** Maintain a durable, monotonic minimum per full peer identity across
   connections, routes and restarts. A new v2 pairing commits minimum 2 with the pin. For an
   upgraded peer, set it to 2 no later than local v2 establishment (§4.5), before handing out the
   channel. If persistence fails, fail admission rather than falling back.

   The listener MUST check the minimum when it resolves a v1 first message and **again at
   establishment**, after authenticating the first nonempty v1 application record but before
   releasing those bytes or taking any action. Refuse silently if the minimum is 2. Both sides
   MUST serialize the final v1 check and admission with raising the minimum. A cached decision
   from message 1 is not enough.

   Once the local minimum is 2, **no new v1 session may become established** for that identity.
   Already-established v1 sessions may finish with v1 guarantees; do not interrupt them or
   relabel them as v2. Revocation still applies. A v1 lookup MUST resolve to the same peer
   record as v2, not a separate lower minimum keyed only by X25519.
5. **Legacy enrollment.** A v1-only dialer record may initially have just an X25519 key.
   Accept its missing ML-KEM key only via authenticated enrollment: verify the supplied full
   identity, match its X25519 half to the established v1 peer and enforce §3. Upgrade the
   existing record in place, preserving its policy. This authenticates enrollment classically;
   later v2 use cannot strengthen the original enrollment. For independent trust, pair afresh
   with an authenticated v2 offer.
6. **Retirement.** Deploy dual readers before enabling v2 dials. Set an explicit cutoff after
   which both sides reject v1 regardless of stored capability.

## 10. Test vectors and state tests

These are requirements for future fixtures, not results. Every implementation MUST pass the
same vectors. Fix both parties' static key material, `e_i`, the seed of `ek1`, `e_r`, the
encapsulation randomness for `ct1`, `ct2`, `ct3` as applicable, the route, the purpose and
(in pairing) `S`. Expected outputs: the prologue, both messages, `hash`, `k_d`, `k_l`, the confirmation
record, and a sequence of records in both directions including a rekey and a close.

Positive: session; pairing.

Negative cases, all of which MUST be rejected:

- message 1 with a wrong route, mode, purpose length, version byte, or listener fingerprint;
- message 1 and message 2 one byte short, one byte long, and with one bit flipped at each field;
- an ephemeral or static X25519 key of small order, in each position;
- `ek1`, `ek_i` or `ek_r` failing `KEM.Check`;
- pairing with the wrong `S` (the dialer refuses message 2);
- pairing where `ek_r` does not match the fingerprint;
- a session where the listener encapsulates to a key other than the dialer's (the dialer refuses);
- no confirmation; a data record first; a confirmation after data; a replayed message 1 followed
  by a replayed confirmation from the earlier session;
- a forged record followed by a genuine one; data after `CLOSE`; a 16,657-byte record; non-zero
  padding; an unknown flag;
- a v1 first message to a listener whose minimum for that peer is 2.

State tests MUST also cover:

- Read and answer v1 message 1, establish v2 for that peer, then receive the first v1 data
  record. Refuse it without delivering bytes or marking the device seen. Repeat on the dialer
  with an outstanding v1 answer. Check the minimum after restart and on another route.
- Let an already-established v1 session finish across upgrade. No new v1 admission may follow.
- Refuse a different ML-KEM key for a pinned X25519 key, including concurrent approvals.
  Preserve the original pin and grants. Repeating the identical pin never lowers the minimum.
- Cancel or time out while unconfirmed. Check that neither key remains usable and the
  application receives nothing. Review erasure separately from wire tests.

A dialer-only implementation whose platform has no deterministic encapsulation checks `ct1` by
injecting the encapsulation, as the Swift tests do for v1.

## Decisions and questions for independent review

The [model's proposed changes](model/README.md#proposed-spec-changes) inform these decisions.
See also the [model assumptions](model/README.md#abstractions-and-what-they-could-hide).

1. Review the final `MixKey(hash)` followed by split and the concrete hybrid key schedule.
   The symbolic model assumes ideal hashes and independent KDF outputs.
2. Keep empty associated data for confirmation. The model binds the context through the keys,
   but assumes key-committing AEAD; ChaCha20-Poly1305 does not provide that property. Review
   whether to authenticate `hash` explicitly as well.
3. Keep `ct3` in pairing. It checks possession of the candidate ML-KEM key, a different goal
   from knowing `S`. The model did not test removing it.
4. Keep the KEM fields encrypted. In particular, do not assume a clear `ct3` hides the
   recipient's key. The model does not establish ciphertext anonymity.
5. Compare this custom construction with a reviewed hybrid handshake before freezing it. Do
   not transfer a proof for a different pattern or KEM to this protocol.
6. Confirm the 16-byte purpose space suffices for intended applications.

## Before this ships

- [x] [Draft 0 symbolic model and recorded results](model/README.md#results), including
  separate listener recheck and pin uniqueness variants.
- [ ] Align the model with draft 1 and check the combined rules, including both sides of
  concurrent v1/v2 admission, against §1.1. Document any assumptions left outside the model.
- [ ] Review by a second cryptographer, with the open questions above answered.
- [ ] Rust, Swift and Kotlin implementations passing section 10's vectors, negative ones included.
- [ ] ML-KEM known-answer tests (NIST ACVP) against each platform's implementation, and a check
  that each one performs `KEM.Check`.
- [ ] Fuzzing of the three message parsers and the record opener.
