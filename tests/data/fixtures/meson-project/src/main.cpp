#include <iostream>
#include "util.h"

int main() {
    int total = add(1, 2);
    std::cout << "total = " << total << std::endl;
    std::cout << "missing = " << undefined_var << std::endl;
    return 0;
}
