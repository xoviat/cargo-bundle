// The GUI half of the Go example: cargo-bundle builds this main package
// with `go build` and, for Windows release builds, links it with
// `-ldflags=-H=windowsgui` because its executable table sets `gui = true`.
package main

import "fmt"

func main() {
	fmt.Println("hello from Go")
}
