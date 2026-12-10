// main() comes from the port's compiled catch_main.cpp.
#include <catch2/catch_test_macros.hpp>
#include <catch2/matchers/catch_matchers_string.hpp>
TEST_CASE("catch2 consumer") {
    REQUIRE(1 + 1 == 2);
    REQUIRE_THAT(std::string("cmod"), Catch::Matchers::StartsWith("cm"));
}
