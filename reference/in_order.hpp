// SPDX-License-Identifier: AGPL-3.0-only
// Stand-ins for hash tables that keep what they hold in the order it came, as the port does. Never shipped.
#pragma once

#include <algorithm>
#include <utility>
#include <vector>

struct InOrderSet : std::vector<int>
{
    using std::vector<int>::vector;

    size_t count(int value) const { return std::count(begin(), end(), value); }
    void   insert(int value)
    {
        if (!count(value))
            push_back(value);
    }
};

template<class Key, class Value> struct InOrderMap : std::vector<std::pair<Key, Value>>
{
    Value &operator[](const Key &key)
    {
        for (auto &known : *this)
            if (known.first == key)
                return known.second;

        this->emplace_back(key, Value());

        return this->back().second;
    }
};
