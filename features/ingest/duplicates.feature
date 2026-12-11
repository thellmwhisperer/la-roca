# language: en

@acceptance @ingest
Feature: Doctor reports historical duplicate sessions
  Sibling sessions share every id character but the last, the start and the
  title. Doctor names them and the SELECT that lists them; it changes nothing.

  Scenario: Two sibling sessions give one duplicate-sessions warning
    Given an extracted Anthropic export with two sibling sessions is ready to ingest
    When I run ingest with the export path
    And I run doctor
    Then doctor warns of 1 extra row in 1 group with the SELECT that lists them

  Scenario: A shared id stem with different starts is not a duplicate
    Given an extracted Anthropic export is ready to ingest
    When I run ingest with the export path
    And I run doctor
    Then doctor carries no duplicate-sessions warning

  Scenario: Doctor leaves duplicate sessions in place
    Given an extracted Anthropic export with two sibling sessions is ready to ingest
    When I run ingest with the export path
    And I run doctor
    Then the corpus session and exchange counts are the same before and after doctor

  Scenario: Doctor without the corpus plugin carries no duplicate-sessions warning
    Given the roca-corpus plugin is uninstalled
    When I run read-only doctor on the home without the corpus plugin
    Then doctor carries no duplicate-sessions warning

  Scenario: An orphan sibling of a source session is folded into it on ingest
    Given an OpenCode source session and its orphan sibling are ready to ingest
    And a Hermes source session and its orphan sibling are ready to ingest
    When I run ingest
    Then the Hermes exchange and orphan remap point to the source session
    And the Hermes sibling with text missing from the source stays in the corpus
    And the OpenCode conversation and orphan remap point to its only session
    When I run ingest again
    Then ingest reports no errors
    And the OpenCode conversation and orphan remap point to its only session
    When I run doctor
    Then doctor carries no duplicate-sessions warning

  Scenario: An orphan sibling saved under an older machine name is folded into it on ingest
    Given a Hermes source session and its orphan sibling are ready to ingest
    And the Hermes orphan siblings were saved under an older machine name
    When I run ingest
    And I run doctor
    Then doctor carries no duplicate-sessions warning
    And the Hermes exchange and orphan remap point to the source session
    And the Hermes sibling with text missing from the source stays in the corpus

  Scenario: An orphan sibling whose only extra answer is a placeholder is folded into it on ingest
    Given a Hermes source session and its orphan sibling with placeholder answers are ready to ingest
    When I run ingest
    Then ingest reports no errors
    When I run doctor
    Then doctor carries no duplicate-sessions warning
    And the Hermes session and exchange remaps point to the unanswered source turns

  Scenario: A rewound Desktop conversation is one session with every turn
    Given the transcripts of a rewound Desktop conversation are ready to ingest
    When I run ingest
    And Desktop records the rewind and I run ingest again
    Then the child session holds the shared turn and both branches
    When I run ingest again
    Then the child session holds the shared turn and both branches
    When the child transcript grows and I run ingest again
    Then the child session holds all four turns and the old turn's tool and thinking

  Scenario: A grown session that dedup removed comes back whole
    Given a Claude session is ready to ingest
    When I run ingest
    And the ingested Claude session is deleted from the corpus
    And a second exchange is appended and I run ingest again
    Then ingest reports no errors
    And the restored Claude session contains both exchanges
