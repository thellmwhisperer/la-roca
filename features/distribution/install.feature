# language: en

@journey @install
Feature: The full installation cycle
  As an operator trying La Roca out on a machine of their own
  I want to install, use, stop and uninstall leaving no residue
  so that the machine is left as it was if I decide I do not want it.

  Background:
    Given a clean HOME with no trace of Roca

  @fast @acceptance
  Scenario: Installing bundles the core and optional vector executable with the domain stores
    When I run the installer for the current platform
    Then the command exits with code 0
    And the binaries directory contains only "roca" and "roca-vector"
    And the bundled resident plugin "roca-ops" is installed without an executable
    And the bundled resident plugin "roca-corpus" is installed without an executable
    And the bundled journey plugin "roca-cron" is installed without an executable
    And the bundled executable plugin "roca-vector" is installed with dormant state
    And the core file is a static binary with no third-party dynamic dependencies
    And there is no Python virtual environment in the HOME
    And there is no embedded interpreter in the HOME
    And running "roca --version" exits with code 0
    And the output of "roca --version" contains the version and the source SHA
    And running "roca-vector --version" exits with code 0
    And the output contains the installed version

  @fast
  Scenario: Querying works without anything having been started
    Given La Roca is installed and initialized
    And the runtime is not started
    When I run "roca query 'memories' --json"
    Then the command exits with code 0
    And the JSON output has "engines" not empty
    And no resident process has been started

  @fast @acceptance
  Scenario: Read-only init refuses to reinitialize and keeps the database
    Given plugins are disabled
    And La Roca is installed and initialized with data
    When I run "roca --read-only init" in a terminal and answer "reinitialize"
    Then the command exits with a code other than 0
    And the output contains "read-only mode"
    When I exec the SQL "SELECT count(*) AS n FROM main.memories WHERE content = 'the installation cycle anchor'" as json
    Then the command exits with code 0
    And the JSON output has "rows[0].n" equal to "1"

  @fast @acceptance
  Scenario: A half installation converges on the next one
    Given La Roca is installed and initialized
    When I launch the installer of a new version and kill it with SIGKILL halfway
    Then the binary that was active still answers "roca --version"
    And the active version is still the previous complete one
    When I run the installer of that new version again and let it finish
    Then the command exits with code 0
    And "roca --version" reports the new version
    And no partial installation tree is left in the HOME

  @fast
  Scenario: A previous complete installation is recognized and not redone
    Given La Roca is installed at the target version
    When I run the installer of that same version
    Then the command exits with code 0
    And the output contains "already installed"
    And the active binary has not changed inode

  @fast
  Scenario: The installer never overwrites a file that is not its own
    Given a clean HOME with no trace of Roca
    And there is a regular file named "roca" in the binaries directory
    When I run the installer for the current platform
    Then the command exits with a code other than 0
    And the output names the file it refuses to overwrite
    And that file keeps its original content

  @fast
  Scenario: The installer never overwrites a file that is not its own, even with --force
    Given a clean HOME with no trace of Roca
    And there is a regular file named "roca" in the binaries directory
    When I run the installer for the current platform with --force
    Then the command exits with a code other than 0
    And the output names the file it refuses to overwrite
    And that file keeps its original content

  @fast @acceptance @plugin-staging
  Scenario: Plugin staging leftovers are swept on installation
    Given abandoned bundled plugin staging folders
    When I run "roca _install-bundled-plugins --json"
    Then the command exits with code 0
    And no bundled plugin staging folders remain

  @fast @acceptance @plugin-staging
  Scenario Outline: A just-created plugin staging folder survives installation
    Given a just-created "<kind>" staging folder without a lock
    When I run "roca _install-bundled-plugins --json"
    Then the command exits with code 0
    And the just-created staging folder still exists

    Examples:
      | kind             |
      | bundle           |
      | schema-preflight |

  @fast @acceptance @plugin-staging
  Scenario: Plugin staging stays empty after repeated installations
    When I run "roca _install-bundled-plugins --json"
    Then the command exits with code 0
    And no bundled plugin staging folders remain
    When I run "roca _install-bundled-plugins --json"
    Then the command exits with code 0
    And no bundled plugin staging folders remain

  @fast @acceptance @plugin-staging
  Scenario: A vector worker claim whose pid was reused does not block installation
    Given a vector worker claim naming a live process with another start identity
    When I run "roca _install-bundled-plugins --json"
    Then the command exits with code 0
    And the stale vector worker claim is gone

  @fast @acceptance @plugin-staging
  Scenario: Plugin staging held by another process is preserved without waiting
    Given a bundled plugin staging folder locked by the test process
    When I install bundled plugins while the staging lock is held
    Then the command exits with code 0
    And the held staging folder and lock file still exist
    When the test process releases the staging lock
    And I run "roca _install-bundled-plugins --json"
    Then the command exits with code 0
    And no bundled plugin staging folders remain

  @fast @acceptance @plugin-staging
  Scenario: Plugin staging cleanup preserves installed plugin data
    Given installed plugin databases and their sidecar files
    And abandoned bundled plugin staging folders
    When I run "roca _install-bundled-plugins --json"
    Then the command exits with code 0
    And no bundled plugin staging folders remain
    And every installed plugin directory and data file still exists

  @fast @acceptance @plugin-staging
  Scenario Outline: Plugin staging filesystem failures are reported safely
    Given the plugin staging filesystem fails at "<location>"
    When I run "roca _install-bundled-plugins --json"
    Then the command exits with a code other than 0

    Examples:
      | location       |
      | plugin root    |
      | stage creation |

  @fast @acceptance @plugin-staging
  Scenario: Staging sweep never blocks a query on an unremovable leftover
    Given an initialized home for the staging sweep
    And an old "unremovable" plugin staging folder
    When I run "roca exec 'SELECT count(*) FROM plugin_roca_ops.memories'"
    Then the command exits with code 0
    And the staging query prints the memory count

  @fast @acceptance @plugin-staging
  Scenario: Staging sweep never blocks installation on an unremovable leftover
    Given an initialized home for the staging sweep
    And an old "unremovable" plugin staging folder
    When I run "roca _install-bundled-plugins --json"
    Then the command exits with code 0
    And the old staging folder still exists

  @fast @acceptance @plugin-staging
  Scenario: Staging sweep never blocks installation on an invalid lock file
    Given the plugin staging filesystem fails at "lock file"
    When I run "roca _install-bundled-plugins --json"
    Then the command exits with code 0

  @fast @acceptance @plugin-staging
  Scenario: Staging sweep keeps an old folder whose contents were just written
    Given an initialized home for the staging sweep
    And an old plugin staging folder holding a file written a moment ago
    When I run "roca _install-bundled-plugins --json"
    Then the command exits with code 0
    And the old staging folder still exists
    When I run "roca doctor --json"
    Then the command exits with code 0
    And doctor lists no plugin staging folder

  @fast @acceptance @plugin-staging
  Scenario: Staging sweep reports an unremovable leftover in doctor JSON
    Given an initialized home for the staging sweep
    And an old "unremovable" plugin staging folder
    When I run "roca doctor --json"
    Then the command exits with code 0
    And doctor lists the old staging folder with 5 bytes and cause "permission denied"

  @fast @acceptance @plugin-staging
  Scenario: Staging sweep preserves a leftover diagnosis after partial deletion
    Given an initialized home for the staging sweep
    And an old "unremovable" plugin staging folder
    And the old staging folder has an unlocked lock file
    When I run "roca _install-bundled-plugins --json"
    Then the command exits with code 0
    When I run "roca doctor --json"
    Then the command exits with code 0
    And doctor lists the old staging folder with 5 bytes and cause "permission denied"
    When I run "roca doctor --json"
    Then the command exits with code 0
    And doctor lists the old staging folder with 5 bytes and cause "permission denied"

  @fast @acceptance @plugin-staging
  Scenario: Staging sweep reports an unremovable leftover in doctor text
    Given an initialized home for the staging sweep
    And an old "unremovable" plugin staging folder
    When I run "roca doctor"
    Then the command exits with code 0
    And doctor prints the old staging folder and "permission denied" on one line

  @fast @acceptance @plugin-staging
  Scenario: Staging sweep reports a removable leftover without deleting it in read-only doctor
    Given an initialized home for the staging sweep
    And an old "removable" plugin staging folder
    And staging commands use read-only mode
    When I run "roca doctor --json"
    Then the command exits with code 0
    And doctor lists the old staging folder with 5 bytes and cause "read-only"
    And the old staging folder still exists

  @fast @acceptance @plugin-staging
  Scenario: Staging sweep reports no leftover in doctor text
    Given an initialized home for the staging sweep
    When I run "roca doctor"
    Then the command exits with code 0
    And the output contains "plugin staging: none leftover"

  @fast @acceptance @residents
  Scenario: Installing retires the residents an MCP session left running
    Given La Roca is installed and initialized
    And semantic search is answered by a stand-in vector resident
    And an MCP session started with a PATH without ~/.local/bin has called roca_vector_query once
    And the stand-in vector resident was told the installed roca
    When I run "roca _install-bundled-plugins --json"
    Then the command exits with code 0
    And no resident of the home listens any more
    When the MCP session calls roca_vector_query "harbor lantern" again
    Then the response is not an error
    And the stand-in vector resident was told the installed roca
