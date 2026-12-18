#include "BitstreamReader.h"

// Reads the fixed general profile/tier/level section of an HEVC configuration record.
// The caller supplies exactly thirteen checked bytes, starting at configurationVersion.
extern "C" void aster_hevc_profile(const uint8_t* data, uint8_t* profile)
{
  CBitstreamReader reader(data, 13);
  reader.SkipBits(8);
  profile[0] = static_cast<uint8_t>(reader.ReadBits(2));
  profile[1] = static_cast<uint8_t>(reader.ReadBits(1));
  profile[2] = static_cast<uint8_t>(reader.ReadBits(5));
  for (int i = 3; i < 14; ++i)
    profile[i] = static_cast<uint8_t>(reader.ReadBits(8));
}
