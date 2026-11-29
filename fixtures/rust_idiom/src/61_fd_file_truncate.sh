# `exec 3>f` OPENS the file at exec time, so it truncates: a second
# `exec 3>f` starts from an empty file instead of appending onto the first
# run's bytes (the rendered program used to open lazily at `>&3` with append).
exec 3>ef.txt
echo one >&3
exec 3>&-
cat ef.txt
exec 3>ef.txt
echo two >&3
exec 3>&-
cat ef.txt
