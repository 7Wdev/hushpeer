#!/usr/bin/env bash
# Fetches the official HQC v5.1.0 vectors for HQC-1 (public domain) into kat/ and checks their
# hashes against kat/SHA256SUMS. Only the #[ignore]d tests need them (README of tests/kat.rs).
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p kat
P='https://gitlab.com/api/v4/projects/pqc-hqc%2Fhqc/repository/files'
curl -fsS "$P/kats%2Fref%2Fhqc-1%2FPQCkemKAT_32.rsp/raw?ref=v5.1.0" -o kat/hqc-1.rsp
curl -fsS "$P/kats%2Fref%2Fhqc-1%2Fintermediates_values/raw?ref=v5.1.0" -o kat/intermediates-1.txt
curl -fsS "$P/kats%2Frs%2Fhqc-1%2Frs.tv/raw?ref=v5.1.0" -o kat/rs-1.tv
(cd kat && sha256sum -c SHA256SUMS)
