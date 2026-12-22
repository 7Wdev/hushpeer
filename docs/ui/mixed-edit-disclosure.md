# Mixed-script editing in HushPeer

## Invention disclosure draft · 2 December 2026

A writer can place the caret immediately after the English word in `כתבו כאן hello עכשיו` and insert 👩🏽‍💻. The surrounding Hebrew still reads right to left. The emoji belongs on the trailing edge of “hello”. A second possible caret at that logical boundary belongs to the following text. Guessing from the emoji or the first word alone loses that distinction.

### Preserving the visual order of an edit

The composer records the grapheme and edge that own the insertion point. For a single symbol or keycap gesture it resolves the pre-edit paragraph to a permutation of logical character offsets. Let **g** be the visual gap at the chosen grapheme edge, **k** the number of Unicode scalars inserted and **r** the old visual rank of a surviving scalar. Its required rank after the edit is

```text
r′ = r + k · 1[r ≥ g]
```

The resolver checks the default layout first. If needed it tries extending a neighboring directional phrase or grouping the gesture with its adjoining word. It tries the shortest candidate span first. A candidate must be representable by nested Unicode isolates and satisfy the rank equation for **every** survivor. With a complete permutation this leaves exactly the chosen gap for the inserted scalars. Repeated letters have distinct byte offsets, so exchanging identical-looking letters cannot pass the test. If no candidate fits, ordinary paragraph layout wins. The document buffer retains logical character order. HushPeer carries the selected span in its existing message isolate format.

The test uses visual ranks within a paragraph. Pixel positions can change with shaping, alignment and line breaks. A soft wrap can change which text appears on the current line. The algorithm does not prove a fixed screen coordinate across reflow. Its extra work scales with the candidate count and the cost of resolving the edited paragraph. There is no remote inference step.

### Typing a word inside a number

Suppose a writer clicks between the third and fourth digits of 123456 in an Arabic paragraph. Inserting an English letter can split the number into runs that exchange places. The old visual ranks identify both halves even if all six digits are identical.

The composer tests the proposed layout against the rank equation above. When a repair is needed, it can store the inserted word in a directional span. To render this span, HushPeer temporarily removes the word, resolves the surrounding number and paragraph, and restores the word at the gap with a deeper embedding level of the word's parity. The word's internal levels preserve its own script and any trailing digits. HushPeer verifies that every surviving character retained its expected visual rank before accepting the repair. The same stored span is used when displaying a sent message.

The rule recognizes Unicode decimal digits and accepts a decimal, grouping, time or date separator when it touches a digit on the other side. It applies to typing, whole-word insertion and replacing selected interior digits. The keyboard layout provides a hint for ambiguous input. A letter supplies its own direction. A language tag with an explicit script can distinguish Punjabi in Gurmukhi from Punjabi in Arabic script. [Unicode bidirectional algorithm](https://www.unicode.org/reports/tr9/) · [W3C language tag guidance](https://www.w3.org/International/questions/qa-choosing-language-tags)

### Inferring the language around a quotation

> Changed on 22 December 2026 (round 13): the quotation feature is now one of the sixteen weights
> of the direction model and is fitted together with the others, so the separate coefficient and
> its trainer described below are gone. Since round 14 the words inside a quotation also count for
> nothing else, and the same weight covers speech reported without quotation marks. The sixteen
> evaluation cases still score 16/16. See
> [the direction document](bidi-intent.md).

The paragraph model now has a learned quotation feature. If a quotation contains words, count the surrounding RTL and LTR words and compute `q = (R − L)/(R + L)`. A quotation with no surrounding words contributes zero. An unfinished quote needs at least two surrounding words to contribute. The tokenizer distinguishes punctuation delimiters from characters inside a word or technical token. The parser recognizes double quotes, curly double quotes and guillemets, including nested pairs.

The new log odds are the existing personalized log odds plus `17.8042 × q`. A nonzero quotation feature lets this score decide the paragraph even when the first two words are inside the quotation. The coefficient is fitted by minimizing mean logistic loss plus `0.001 × w² / 2` with scalar Newton updates. The original ten personal adjustments still load from existing profiles. This coefficient models a particular structural cue. The sigmoid score has no population-level confidence calibration.

The trainer used 48 generated sentence-and-quotation combinations, each with three delimiter styles and three conversation priors, for 432 observations. Sixteen separately authored evaluation cases included Arabic and Hebrew frames, quote-first messages, incomplete quotes and two quote-only controls. The previous release scored 3/16 and the revised model scored 16/16. Both scored 86/86 on the repository’s earlier labelled set. Neither set measures accuracy in ordinary conversations.

### Editing and recovery

Caret stops, word movement and deletion share extended grapheme boundaries. A family emoji, a flag, a keycap and an Indic conjunct can each occupy one editing unit. Backspace can still remove an individual Arabic or Hebrew vowel. IME revisions are evaluated against the original insertion point and phrase structure. The active IME caret rectangle uses the painted caret’s affinity. Undo and redo restore the active selection edge, direction override and phrase spans along with the text.

In 56 edge insertions across Arabic, Hebrew and English words, the default symbol layout satisfied the rank equation eight times. The revised editor satisfied it 56 times. The cases include both ends of words, vocalization marks, ZWJ emoji, flags, keycaps and mathematical or currency symbols. The regression also serializes each result and restores it for editing.

### Windows verification

The final build passed 49 core tests, 36 UI tests and all seven DirectWrite layout tests. A separate full stress run exercised 41,252 eligible letter and digit insertions at both caret affinities with zero placement failures. The stress corpus checks simulated inputs and scalar ordering.

A release-mode test opened the real composer with isolated app data. In Hebrew and Arabic sentences it placed the caret after “hello”, changed an IME preview to 👩🏽‍💻 and committed it. The measured emoji edge touched the shaped word edge within one pixel. Undo restored the original text and exact caret rectangle. Redo restored the phrase attachment, then Backspace removed the entire emoji. The delivered Windows executable also passed the application's startup smoke test.

In a separate full run of the Windows backend suite, the sandbox clipboard readback and two Credential Manager tests failed. The shared model and composer are used by both desktop and mobile entry points. Native interaction on the other platforms is unverified.

### Research and prior art

- Iakovenko and Hain evaluated ways to identify the language supplying grammatical structure in code-switched text and speech. Their language pairs were English–Mandarin and English–Spanish. The quotation feature and the Arabic/Hebrew evaluation above are HushPeer experiments. [EMNLP 2024 paper](https://aclanthology.org/2024.emnlp-main.330/)
- Goldenberg and colleagues found that directional preferences across 30 bidirectional interface items depend on task and context. Their study addresses interface items. Microsoft’s 2026 editing proposal addresses visual arrow movement directly and describes an Arabic–English user study. [2026 UI direction study](https://doi.org/10.1080/10447318.2026.2663079) · [Visual-order caret movement](https://github.com/MicrosoftEdge/MSEdgeExplainers/blob/main/Editing/bidi-visual-order-caret-movement-explainer.md)
- Unicode specifies bidirectional ordering and default grapheme segmentation. The implementation uses the versions of the Rust Unicode tables in the lockfile. [UAX #9](https://www.unicode.org/reports/tr9/) · [UAX #29](https://www.unicode.org/reports/tr29/)
- US7073138B2 describes mapping cursor positions in bidirectional text and using adjacent or incoming character direction. US9696818B2 describes visually directed selection. Both are relevant to any broad claim about bidi cursors. Earlier HushPeer source already checks whether continuing letters and digits appear beside their anchor. [Cursor positioning patent](https://patents.google.com/patent/US7073138B2/en) · [Selection patent](https://patents.google.com/patent/US9696818B2/en) · [HushPeer baseline](https://github.com/7Wdev/hushpeer/tree/4309bcd)

### Candidate claim for review

A text-editing method captures a grapheme-edge affinity before a symbol insertion, derives a target permutation by reserving a gap in the previous visual ordering, evaluates nested-span modifications against the target ordering of every surviving character, and retains a shortest qualifying span for subsequent edits and serialized display. An associated embodiment replays IME revisions from the same pre-composition state before applying this constraint.

A further candidate covers editing inside a number. The method records the pre-edit visual gap, projects an edit span out of the paragraph for level resolution, restores it at that gap with its own internal directional levels, and retains the span when the surviving characters satisfy the rank constraint. The stored span allows a receiver to reproduce the layout.

The claim to investigate is the combination of the survivor-order constraint, bounded-by-adjacency span search and persistence in the editable message. Novelty and patentability remain unassessed. This document records a proposed invention for review. No patent application has been filed.

### Reproduce

```sh
cargo test --locked -p hushpeer-core -p hushpeer-ui --lib
cargo test --locked -p hushpeer-core --release typing_everywhere_full -- --ignored --nocapture
cargo test --locked --release -p hushpeer-core --lib train_intent_model -- --ignored --nocapture
cargo test --locked -p gpui-pre-windows --lib direct_write::tests
```
