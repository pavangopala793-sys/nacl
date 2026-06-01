#!/bin/bash
set -ex

# 1. Rename directories
for dir in crates/gravitas-*; do
    new_dir="${dir/gravitas/lyriva}"
    mv "$dir" "$new_dir"
done

# 2. Rename in files (excluding .git and target and cache)
find . -type f \( -name "*.rs" -o -name "*.toml" -o -name "*.md" -o -name "*.txt" \) \
    -not -path "*/target/*" -not -path "*/.git/*" -not -path "*/out/*" -not -path "*/.gitnexus/*" | while read -r file; do
    
    # Handle the GravitasEngine -> LyrivaEngine overlap
    # First, rename existing LyrivaEngine to LyrivaExecutor
    sed -i 's/LyrivaEngine/LyrivaExecutor/g' "$file"
    
    # Now rename GravitasEngine to LyrivaEngine
    sed -i 's/GravitasEngine/LyrivaEngine/g' "$file"
    
    # Case sensitive generic renames
    sed -i 's/Gravitas/Lyriva/g' "$file"
    sed -i 's/gravitas/lyriva/g' "$file"
    
    # Rename Gravitan to Lyriva
    sed -i 's/Gravitan/Lyriva/g' "$file"
    sed -i 's/gravitan/lyriva/g' "$file"
    
done

