fn main() {
    std::process::exit(roca::run(std::env::args().skip(1).collect()))
}
