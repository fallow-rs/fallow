# Prints the median and range of the dumps of one callgrind run. The first five runs warm the process.
my ($n,$bench,$r,@f)=@ARGV; my (@v,@c);
for my $f (@f){ open F,$f; my($t,@s); while(<F>){ $t=$1 if /^desc: Trigger: Client Request: run(\d+)/; @s=split ' ',$1 if /^(?:summary|totals): ([\d ]+)/ }
  next unless defined $t && $t>=5; push @v,$s[0];
  push @c,$s[0]+10*($s[3]+$s[4]+$s[5])+100*($s[6]+$s[7]+$s[8]) if @s>=9; }
sub show { my ($k,@x)=@_; @x=sort{$a<=>$b}@x; printf "%s %s %s %s n=%d median %.4f (%.4f to %.4f) M\n",$n,$bench,$r,$k,scalar@x,$x[@x/2]/1e6,$x[0]/1e6,$x[-1]/1e6 }
die "no dump for $n $bench\n" unless @v; show('instr',@v); show('cycles',@c) if @c;
