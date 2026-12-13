# frozen_string_literal: true
require "yaml"
require "date"
require "open3"
SCOPE = %w[src native assets scripts tests testdata features .github .cargo
           Makefile build.rs Cargo.toml Cargo.lock install.sh plugin.json mcp.json].freeze

def validate(record, files)
  return unless record.fetch("status") == "removed"
  label = record.fetch("id")
  forbid = record.fetch("forbid")
  paths = Array(forbid["paths"])
  needles = Array(forbid["strings"]) + Array(forbid["symbols"])
  entries = paths + needles
  raise "#{label}: empty forbid" if entries.empty? || entries.any? { |v| v.strip.empty? }
  files.each do |name, body|
    paths.each do |pattern|
      match = pattern.end_with?("/**") ? name.start_with?(pattern.delete_suffix("**")) : File.fnmatch?(pattern, name, File::FNM_PATHNAME)
      raise "#{label}: forbidden path #{name}" if match
    end
    needles.each do |needle|
      if needle.include?("::")
        pattern, needle = needle.split("::", 2)
        prefix, suffix = pattern.split("**", 2)
        raise "#{label}: invalid scoped literal" if !suffix || needle.empty?
        next unless name.start_with?(prefix) && name.end_with?(suffix)
      end
      raise "#{label}: forbidden content in #{name}" if body.include?(needle.b)
    end
  end
end

# Exercise both sides of the path scope before inspecting the checkout.
sample = {"status"=>"removed", "id"=>"fixture", "forbid"=>{"strings"=>["src/**.rs::forbidden"]}}
validate(sample, {"tests/sample.rs"=>"forbidden"})
begin
  validate(sample, {"src/nested/sample.rs"=>"forbidden"})
  abort "scoped rule did not reject its fixture"
rescue RuntimeError => e
  raise unless e.message.include?("forbidden content")
end
names, status = Open3.capture2("git", "ls-files", "-z", "--", *SCOPE)
abort "git ls-files failed" unless status.success?
files = names.split("\0").to_h { |name| [name, File.binread(name)] }
records = Dir.glob(".slop/dragons/*.yaml")
abort "missing registry" if records.empty?
records.each { |path| validate(YAML.safe_load(File.read(path), permitted_classes: [Date]), files) }
puts "Checked #{records.size} adjacent features"
