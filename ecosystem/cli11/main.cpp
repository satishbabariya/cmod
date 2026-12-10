#include <CLI/CLI.hpp>
#include <algorithm>
#include <cstdio>
#include <string>
#include <vector>
int main() {
    CLI::App app{"consumer"};
    int count = 1;
    std::string name;
    app.add_option("--count", count);
    app.add_option("--name", name);
    std::vector<std::string> args{"--name", "cmod", "--count", "3"};
    std::reverse(args.begin(), args.end());  // CLI11 takes a vector last argument first
    app.parse(args);
    std::printf("cli11: %s %d\n", name.c_str(), count);
    return 0;
}
