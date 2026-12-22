// Contoh codec JavaScript untuk Device Profile di ChirpStack.
// Sesuaikan dengan payload node yang dipakai. Backend mengharapkan object:
//   { "flow_m3h": <debit m3/jam>, "total_m3": <totalizer m3> }
//
// Contoh payload biner sederhana dari node:
//   byte 0-3 : totalizer pulse count, uint32 little-endian
//   byte 4-5 : debit sesaat x100 (m3/jam), uint16 little-endian
// Ganti K_FACTOR_LITER_PER_PULSE sesuai manual flow meter.
var K_FACTOR_LITER_PER_PULSE = 100;

function decodeUplink(input) {
  var b = input.bytes;
  if (b.length < 6) {
    return { errors: ["payload terlalu pendek: " + b.length + " byte"] };
  }
  var pulses = (b[0] | (b[1] << 8) | (b[2] << 16) | (b[3] << 24)) >>> 0;
  var flowX100 = b[4] | (b[5] << 8);
  return {
    data: {
      total_m3: pulses * K_FACTOR_LITER_PER_PULSE / 1000,
      flow_m3h: flowX100 / 100
    }
  };
}
