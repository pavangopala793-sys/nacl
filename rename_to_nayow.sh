#!/bin/bash
set -ex

# 1. Rename directories
for dir in crates/lyriva-*; do
    new_dir="${dir/lyriva/nayow}"
    mv "$dir" "$new_dir"
done

# 2. Rename in files (excluding .git and target and cache)
find . -type f \( -name "*.rs" -o -name "*.toml" -o -name "*.md" -o -name "*.txt" \) \
    -not -path "*/target/*" -not -path "*/.git/*" -not -path "*/out/*" -not -path "*/.gitnexus/*" | while read -r file; do
    
    # Case sensitive generic renames
    sed -i 's/Lyriva/Nayow/g' "$file"
    sed -i 's/lyriva/nayow/g' "$file"
    
done
