# Security reporting

This is a proposed policy for maintainer review; it does not establish a response-time guarantee or an independent security certification.

Report suspected security vulnerabilities privately through GitHub's "Report a vulnerability" option in the repository's Security tab, if enabled. If it is unavailable, ask the maintainer for a private reporting channel without posting exploit details, credentials, personal data or affected users' files in public issues.

A useful report includes the affected Aster version, Windows version, a minimal safe description of the affected component and impact, relevant sanitized logs, and the proposed mitigation. Do not access other people's systems or data to validate a report.

For maintainers: verify the report, reproduce it in an isolated test environment, add regression tests, review affected versions, and coordinate a fix and an advisory as appropriate. A passing dependency audit is not proof that the application has no vulnerabilities.
