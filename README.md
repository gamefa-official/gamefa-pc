# ONNX Runtime for processors without AVX2

The prebuilt library that Gamefa for Windows links (pykeio/ort-artifacts, ONNX Runtime 1.31) is made with `/arch:AVX2`
as a whole, so a computer whose processor has no AVX2/BMI2 (made before about 2013) can't start the program at all.
This branch makes the same library, from the same sources, without that one flag. The fast code for newer processors
stays: ONNX Runtime chooses it by itself when the program runs.
