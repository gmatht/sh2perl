#!/bin/bash
if [ -nt /a /b ]; then echo nt; fi
if [ -ot /a /b ]; then echo ot; fi
if [ -ef /a /b ]; then echo ef; fi
