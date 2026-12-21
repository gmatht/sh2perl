#!/bin/bash
# M6a witness: the third herestring case (>/dev/null <<< data)
tr 'a-z' 'A-Z' <<< "hello" > /dev/null
echo "done"
