# Pictures of the grip buttons

The game has no pictures of L4, R4, L5 and R5. These are our own drawings, in the
style of its Xbox triggers. The letters are outlines of
[Zen Kaku Gothic New](../ZenKakuGothicNew-OFL.txt).

The engine loads the `.dds` files. After a change to an `.svg`, make them again
(librsvg and ImageMagick):

```sh
for n in l4 r4 l5 r5; do
  rsvg-convert $n.svg | convert - -define dds:compression=none -define dds:mipmaps=0 $n.dds
done
```

Keep them at 48x48 and leave the four lowest rows empty: the skill list cuts them off.
