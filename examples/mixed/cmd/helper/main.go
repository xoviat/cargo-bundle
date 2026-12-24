// The Go half of a mixed-language bundle: cargo-bundle runs `go build` in
// this file's directory, so every `.go` file of the main package is
// included.
package main

import "fmt"

func main() {
	fmt.Println("hello from Go in a mixed bundle")
}
