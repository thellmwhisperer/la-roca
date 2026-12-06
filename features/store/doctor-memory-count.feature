# language: en

@store
Feature: Doctor reports the memory count

  Scenario: roca doctor counts a memory written with roca store
    Given a home made by roca init that ingested an agent session mentioning "harbor lantern"
    When I run 'roca store --content "count check" --origin human --layer discovery'
    Then the command exits with code 0
    When I run 'roca doctor --read-only'
    Then the command exits with code 0
    And the output contains "· 1 memories"

  Scenario: roca doctor counts plugin rows and excludes their core copies during migration
    Given a home made by roca init that ingested an agent session mentioning "harbor lantern"
    And the core memories table holds "shared with ops"
    And the core memories table holds "shared with ops"
    And the core memories table holds "shared with corpus"
    And the corpus memories table holds "shared with corpus"
    And the corpus memories table holds "shared with ops"
    When I run 'roca store --content "shared with ops" --origin human --layer discovery'
    Then the command exits with code 0
    When I run 'roca store --content "shared with ops" --origin agent --layer discovery'
    Then the command exits with code 0
    When I run 'roca migrate'
    Then the command exits with code 0
    And the output contains "migration: verified"
    When I run 'roca doctor --read-only'
    Then the command exits with code 0
    And the output contains "· 4 memories"

  Scenario: roca doctor counts core-only content once before and after cutover
    Given a home made by roca init that ingested an agent session mentioning "harbor lantern"
    And the core memories table holds "core-only memory"
    And the core memories table holds "core-only memory"
    When I run 'roca doctor --read-only'
    Then the command exits with code 0
    And the output contains "· 1 memories"
    When I run 'roca migrate'
    Then the command exits with code 0
    And the output contains "migration: verified"
    When I run 'roca doctor --read-only'
    Then the command exits with code 0
    And the output contains "· 1 memories"
    Given serving = "cutover" is written under layout in config.toml
    And the core database is moved offline
    When I run 'roca doctor --read-only'
    Then the command exits with code 0
    And the output contains "· 1 memories"

  Scenario: roca doctor keeps the core and corpus row count without roca-ops
    Given a home made by roca init that ingested an agent session mentioning "harbor lantern"
    And roca_ops = false is written under features in config.toml
    And the core memories table holds "same content"
    And the core memories table holds "same content"
    And the corpus memories table holds "same content"
    When I run 'roca doctor --read-only'
    Then the command exits with code 0
    And the output contains "· 3 memories"
