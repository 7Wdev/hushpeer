# M5b layouts §4.3, "Whose key is it?", and orch's cure

*Reference implementor, 2026-12-30.* Text: `docs/spec/M5b-layouts.md` §4.3 on `claude/m5b-draft` at 6817a4c1.

Orch's cure (issue #1, after 00:40 UTC) has three rules:
1. The first join key by which an account has shown a `Devices` counts for good. Each app keeps it and hands it on. A second one only warns.
2. A session has the last word.
3. An operation with an unknown key is in the log without effect, and what builds on it goes on.

Of the four questions, the fourth was tested: `reference/group_log/inert_check.py` on `draft2.py`, which now has an `inert` set. The first three were answered by reading the rules.

## 1. One state?

Yes, with two sentences added, if these are the inputs:
- the set of operations;
- for each reign, which `Accept` came first;
- for each account, which join key came first;
- the session claims, as a set of (device, key).

Each app works out the known keys as the smallest set closed under rules 1 to 4, which makes them a function of these inputs; §6.3 then has one state. **The two sentences:**

- **"First" counts at arrival, also for an operation that had no effect then.** An `Accept` from a device whose key an app learns later was still got when it came. If "first" counted only from the time the key became known, every app's first `Accept` and first join key would depend on when it had its sessions, so apps would split more often.
- **"A session has the last word" whatever the order.** What a device says of itself in a session replaces every key that a `Devices` names for that device, whether the session comes before or after the `Devices`.

**Also undefined:**
- Whether a later `Devices` replaces the keys that an earlier one named for the same device.
- What a device with two named keys has: both, or neither.

## 2. Two members with different sessions

**When nobody lies,** sessions only confirm keys that `Devices` give anyway, so the states are the same at once.

**They differ only where keys conflict,** or where a key is known only by a session: an account restored from the 24 words, or added a second time. Those members come together once both have had a session **with each device concerned**. A session says the device's own key, not its siblings'.

**A lying adder keeps them apart for good** at every member who never has a session with that device. In a group with sender keys (more than 24 devices) that is most pairs. A lying adder can also hand its newcomer a wrong table of first join keys, as it can lie about the first `Accept`s.

→ **Proposal:** put each account's known `op_key_hash`es into `S` of `state` (§4.4). A difference in keys then shows as an equal `log` with another `state`. The app opens one session with the account whose keys differ, and the two come together by themselves.

## 3. What an adder who knows the seed can do

**First, as written, every `Devices` signed with a join key counts, not only the first.** So the adder can name keys for the account's devices at any time, years later, without even dating back. Orch's rule 1 keeps this, since it is still the first join key. Under that text:
- **For the newcomer:** the adder impersonates them at every member who has no session with the device.
- **For today's owner,** if this adder added them long ago and kept the seed: the adder acts as the owner at those members. It removes anybody, and offers the group to itself and accepts; that `Accept` is good for the current reign if none came before.

→ **A join key signs one `Devices` only:** the first one that came. Later ones by it only warn.

**What is left after that:**
- **The newcomer.** A race at join time, which the adder controls: it sends its own `Devices` together with the `Add`. Then the newcomer's real `Devices` is the second one, and their real operations have no effect at members without a session.
  - The impersonation also takes over whatever the newcomer becomes. Promoted, the fake device acts as an admin. Offered the group, the fake device's `Accept` is good at those members.
  - So "they could as well have added an account of their own" doesn't hold. The owner offers the group to the newcomer, not to the adder.
  - → The newcomer's app sees a `Devices` of its own account that it didn't write, and must say so at once. With the proposal of §2 the members see it too.
- **Somebody who is in already:** an admin adds them again, and that second join key only warns. Orch's cure works.
  - **But keep "and the account isn't the first owner".** The first owner has never shown a `Devices` by a join key. Without that exception, an admin's `Add` of the first owner gives the first owner a *first* join key, which is orch's own attack.
- **The first owner:** nothing, with that exception.
- **Dated back:** "first" by arrival makes dating back useless for an account that is in already. For a newcomer the adder needs no dating back.

**A further hole, without any join key: rule 2 has no revocation condition.** Any device known for an account can name a key for any other device of that account, even a stolen one that was revoked.
- The stolen phone writes a `Devices` under the current manifest, naming its own new key for the owner's other device.
- It then acts as that device, which isn't revoked, at every member without a session with it.
- → As §6.3's rule 1 says for offers: **a `Devices` that has seen a revocation of its own device names nothing.** And **a device's first named key counts; another one for the same device only warns.**

**Also:** a `Devices` signed with a join key must have seen that `Add`. Otherwise it can stand before it, as the newcomer's first `Devices` from before the newcomer was added.

## 4. Does rule 3 open anything in §6.3?

**No.** I gave `draft2.py` (the fifth draft) an `inert` set: such operations are in the graph, but they stand nowhere, aren't good `Accept`s or offers, and revoke and leave nothing.

**Tested** (`inert_check.py 120 1`):
- 60 518 random histories, with each operation but `Create` inert with a chance of a fifth: `Accept`s, offers, `Devices`, `Leave`s and acts.
- Each compared with the same history without the inert operations, where each operation that had one as a parent takes its parents instead.
- **0 differences.**

**Why:** §6.3 speaks of other operations only through standing operations, good `Accept`s, ending offers, and `Devices` and `Leave`s with effect. An inert operation is none of these, and to have seen it is to have seen its parents.

**Two remarks:**
- **Depth** goes through inert operations, so they move the ties of the profile (largest depth, hash) and of 6(g). Anybody can raise their depth with ordinary operations anyway, so this is nothing new.
- **Junk:** every member can now fill the log with inert operations in anybody's name. Each costs a stamp, as any operation does.
