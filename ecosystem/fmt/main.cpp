// fmt::format and fmt::vformat are compiled into the library (format.cc).
#include <fmt/format.h>
#include <fmt/ranges.h>
#include <cstdio>
#include <vector>
int main() {
    std::vector<int> v{1, 2, 3};
    std::string s = fmt::format("fmt: {} {:.2f} {:>4}|", v, 3.14159, 42);
    std::puts(s.c_str());
    return 0;
}
