@acceptance @distribution
Feature: Cron plugin trains
  The cron plugin schedules no work itself; it previews, invokes, observes, and records plugin rides.

  Background:
    Given an isolated La Roca distribution

  Scenario: Dry-run aggregates rides and reports gates without taking the trip
    When the operator previews the default cron train with a gated plugin ride
    Then core ingest appears before the plugin ride and its dependency gate is closed
    And dry-run executes no ride and records no journey

  Scenario: Operator rides sit outside the plugin payload
    When the operator declares a vector_delta ride outside any plugin payload
    Then the nightly train reports 2 rides and names the operator declaration

  Scenario: A failed nightly ride shows in the bare roca menu
    Given bare roca starts with no recorded nightly journeys
    When the operator runs the nightly train with a ride that exits 1
    Then bare roca shows one nightly failure warning and a command to read the ride log
    And bare roca clears the warning after the ride succeeds
