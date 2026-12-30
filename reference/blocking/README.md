# M5c blocking: the word and the rule, from the text alone

The reference model of `docs/spec/M5c-blocking.md` §3.1, §3.3, §3.4 and §3.6 (claude/m5c 814ce468). The findings are in `docs/reports/M5c-rule-reference.md`.

| file | what |
|---|---|
| `word.py` | the 16-byte words: a key word (making, reading, telling a real one from a made-up one) and an introduction word. Readings K-1 to K-6 and I-1, I-2 |
| `word_vectors.py` | ten key words from given inputs, with two refusals for each |
| `intro_vectors.py` | ten introduction words and ten `INTRO_TAG`s (§3.3 of 97f676f3), placeholder labels |
| `door.py` | the rule: from V's ops to an answer for each key, in whole ms, with the 31-step table. The choices the text leaves open are `Readings` |
| `door_cases.py` | 6 cases |
| `door_laws.py` | the laws of §3.6 over random histories, under each reading |
| `door_compare.py` | against `rule.py` (given by its path) |

```
python word_vectors.py
python door_cases.py
python door_laws.py 20000 2
python door_compare.py <path of rule.py> 1500
python door_compare.py <path of rule.py> vectors [out]   # rule.py's 300 vector histories, with my answers
```
