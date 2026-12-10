#include <nlohmann/json.hpp>
#include <cstdio>
int main() {
    auto j = nlohmann::json::parse(R"({"b": [1, 2], "a": "x"})");
    j["c"] = j["b"].size();
    std::printf("json: %s\n", j.dump().c_str());
    return 0;
}
