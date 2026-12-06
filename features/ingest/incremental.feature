# language: en

@acceptance @ingest
Feature: Cheap to repeat
  Fingerprints avoid needless reads and record identities keep growing sessions
  additive and idempotent.

  Scenario: A file whose fingerprint is unchanged is not even opened
    Given a Claude session has already been ingested
    And the unchanged session file can no longer be opened
    When I run ingest again
    Then the file is skipped by fingerprint without an error

  Scenario: Ingest repairs a partial end time recorded by the old Claude reader
    Given an unchanged Claude transcript with a partial end time stored by the old reader
    When I run ingest again
    Then the stored Claude session ends at its last answer

  Scenario: Running ingest twice in a row changes nothing
    Given a Claude session is ready to ingest
    When I run ingest twice in a row
    Then the second ingest has a zero delta
    And the normalized row counts are unchanged

  Scenario: Re-ingesting an updated session adds only the new exchanges
    Given a Claude session with one exchange has already been ingested
    When a second exchange is appended and I run ingest again
    Then exactly one exchange is added
    And no session, thinking block, tool call or memory is added

  Scenario: Repeating a question in Codex history adds a second exchange
    Given a Codex history file with one question has already been ingested
    When the same question is appended and I run ingest again
    Then both questions are stored as in a fresh ingest

  Scenario: Re-ingesting a running Claude session matches ingesting it once after it ends
    Given a running Claude session has already been ingested
    When I append a turn with user text blocks and run ingest again
    And I append a tool call and run ingest again
    And I append its rejection with user text and a later answer and run ingest again
    Then the session end, tool count, verdict and token counts match a fresh ingest

  Scenario Outline: A tool error arriving after the next user message is recorded for <source>
    Given a running <source> session with a tool call has already been ingested
    When I append a user message followed by the tool error and run ingest again
    Then the session end, tool count, verdict and token counts match a fresh ingest

    Examples:
      | source |
      | Claude |
      | Cowork |

  Scenario: A failed re-read of a running Claude session can retry
    Given a running Claude session has already been ingested
    When I append a turn with user text blocks and run ingest again
    And I append a tool call and run ingest again
    Then a shorter transcript can be retried after a tool read failure without losing the call
