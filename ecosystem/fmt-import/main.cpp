// The port's module unit (src/fmt.cc), imported as `import fmt;`, as
// examples/with-deps does.
import fmt;
int main() {
    fmt::print("import fmt: {}+{}={}\n", 1, 2, 1 + 2);
    return 0;
}
