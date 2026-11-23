# Native mioty developer documentation

This experimental extension keeps tenant authorization and inventory shared
with LoRaWAN. Its listener is disabled by default. Network-simulator tests do
not establish physical gateway compatibility or regulatory approval.

- [Configuration and supported scope](../../MIOTY.md)
- [API and event contract](API_CONTRACT.md)
- [Architecture and delivery semantics](ARCHITECTURE.md)
- [Deployment and simulation](DEPLOYMENT.md)
- [RF hardware and regulatory limitations](HARDWARE_AND_REGULATORY.md)
- [Reproducible validation](VALIDATION.md)
- [Disposable Docker demo](LOCAL_DEMO.md)
- [PR scope and review order](PR_REVIEW.md)

The RF contract accepts receive-only and transmit-enabled desired policies.
Receive-only blocks server-requested downlinks. Transmit-enabled permits
scheduling; it does not configure or verify a physical radio. Historical local
handover notes and reports are excluded from the upstream review export.
