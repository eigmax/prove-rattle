fn main() {
    zkm_build::build_program("../guest");
    zkm_build::build_program("../rust-fib");
    zkm_build::build_program("../rust-transformer");
}
