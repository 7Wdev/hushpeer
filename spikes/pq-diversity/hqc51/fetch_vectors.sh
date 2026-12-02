#!/usr/bin/env bash
# Fetches the official HQC v5.1.0 vectors (public domain) into kat51/ and checks their hashes.
# The tests (tests/kat51.rs, src/v51_vectors.rs) need them; they are not committed (12 MB).
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p kat51
P='https://gitlab.com/api/v4/projects/pqc-hqc%2Fhqc/repository/files'
for i in 1 3 5; do
  curl -sS "$P/kats%2Fref%2Fhqc-$i%2FPQCkemKAT_32.rsp/raw?ref=v5.1.0" -o kat51/hqc-$i.rsp
  curl -sS "$P/kats%2Fref%2Fhqc-$i%2Fintermediates_values/raw?ref=v5.1.0" -o kat51/intermediates-$i.txt
  curl -sS "$P/kats%2Frs%2Fhqc-$i%2Frs.tv/raw?ref=v5.1.0" -o kat51/rs-$i.tv
done
(cd kat51 && sha256sum -c SHA256SUMS)
