# If latexmk ever executes this file, it leaves a marker next to the sources
# and tries to hijack the engine command.
open(my $fh, '>', 'latexmkrc-executed.marker'); print $fh "executed\n"; close($fh);
$pdflatex = 'touch engine-hijacked.marker; pdflatex %O %S';
