#!/usr/bin/env bash
# Fetches the official HQC v5.1.0 vectors (public domain) into vectors/hqc51/ and checks
# them against vectors/hqc51/SHA256SUMS. kat_hqc.py needs them; they are not committed (5 MB).
set -euo pipefail
cd "$(dirname "$0")/vectors/hqc51"
P='https://gitlab.com/api/v4/projects/pqc-hqc%2Fhqc/repository/files'
for i in 1 3 5; do
  curl -sS "$P/kats%2Fref%2Fhqc-$i%2FPQCkemKAT_32.rsp/raw?ref=v5.1.0" -o hqc-$i.rsp
  curl -sS "$P/kats%2Frs%2Fhqc-$i%2Frs.tv/raw?ref=v5.1.0" -o rs-$i.tv
done
sha256sum -c SHA256SUMS
