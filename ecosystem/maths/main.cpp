// sebsjames/maths: a library written as C++20 modules (sm.vec, sm.vvec, ...),
// imported from the port as a user would. Its modules import each other.
#include <iostream>
import sm.vec;
import sm.vvec;

int main() {
    sm::vec<float, 3> a = {1, 2, 3};
    sm::vec<float, 3> b = {4, 5, 6};
    std::cout << "maths: cross " << a.cross(b) << " dot " << a.dot(b) << '\n';
    sm::vvec<int> v = {3, 1, 2};
    std::cout << "maths: sum " << v.sum() << " max " << v.max() << '\n';
    return 0;
}
