#ifndef LARP_VIEW_HEAP_LAYOUT_INCLUDED
#define LARP_VIEW_HEAP_LAYOUT_INCLUDED

// The build supplies the descriptor count for each installed variant.
// Match descriptor::host::title_end and its reserved single and staged regions.
#ifndef LARP_VIEW_HEAP_SIZE
#define LARP_VIEW_HEAP_SIZE 1000000u
#endif
static const uint NULL_SLOT = LARP_VIEW_HEAP_SIZE - 1u;
static const uint TITLE_LIMIT = NULL_SLOT - 1u - (1u << 17u) - (1u << 18u);
static const uint HEAP_VIEW_SLOT = TITLE_LIMIT + 1u;

// Byte offset into the table list. The base can be unaligned. Constant
// displacements are whole 32-byte slots, so the three discarded bits
// cannot carry. Mask both the low two bits and any 32-bit wrap carry.
uint tableByteOffset(uint base, uint displacement)
{
    return ((base >> 3u) + (displacement >> 3u)) & 0x1ffffffcu;
}

#endif
