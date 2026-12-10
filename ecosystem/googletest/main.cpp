#include <gmock/gmock.h>
#include <gtest/gtest.h>
#include <vector>
TEST(Consumer, Adds) { EXPECT_EQ(1 + 1, 2); }
TEST(Consumer, Matches) {
    EXPECT_THAT((std::vector<int>{1, 2, 3}), ::testing::ElementsAre(1, 2, 3));
}
int main(int argc, char** argv) {
    ::testing::InitGoogleMock(&argc, argv);
    return RUN_ALL_TESTS();
}
