# language: en

@store
Feature: Doctor memory count

  Scenario: roca doctor counts a memory written with roca store
    Given a home made by roca init that ingested an agent session mentioning "harbor lantern"
    When I run 'roca store --content "count check" --origin human --layer discovery'
    Then the command exits with code 0
    And the output contains "stored: memory"
    When I run 'roca doctor --read-only'
    Then the command exits with code 0
    And the output contains "· 1 memories"

    Given roca_ops = false is written under features in config.toml
    When I run 'roca store --content "legacy count check" --origin human --layer discovery'
    Then the command exits with code 0
    And the output contains "stored: memory"
    When I run 'roca doctor --read-only'
    Then the command exits with code 0
    And the output contains "· 1 memories"

    When roca_ops = true is written under features in config.toml
    And I run 'roca doctor --read-only'
    Then the command exits with code 0
    And the output contains "· 1 memories"

    Given a Codex memory file with content "corpus count check"
    When I run 'roca ingest'
    Then the command exits with code 0
    When I run 'roca migrate'
    Then the command exits with code 0
    And the output contains "source=core batch=1/1 rows=1"
    And the output contains "source=plugin:roca-corpus batch=1/1 rows=1"
    When I run 'roca doctor --read-only'
    Then the command exits with code 0
    And the output contains "· 3 memories"

    Given serving = "cutover" is written under layout in config.toml
    When I run 'roca doctor --read-only'
    Then the command exits with code 0
    And the output contains "· 3 memories"
